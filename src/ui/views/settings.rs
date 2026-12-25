use crate::config::{AppConfig, KeyBinding, ShortcutAction};
use crate::ui::components::{dark_pill_button, pill_badge};
use crate::ui::icons::{icon_button, paint_icon, render_icon, Icon};
use crate::ui::theme::{contrast_text_for, readable_accent_fg, Theme};
use egui::{
    vec2, Color32, Frame, Layout, Margin, Rect, RichText, Rounding, ScrollArea, Stroke, Ui,
};

#[derive(Clone, Debug)]
struct StreamingTabCache {
    stream_tracks_count: usize,
    cache_size_bytes: u64,
    cookies_checked_path: Option<String>,
    configured_cookies_exists: bool,
    default_cookies_exists: bool,
    needs_refresh: bool,
}

impl Default for StreamingTabCache {
    fn default() -> Self {
        Self {
            stream_tracks_count: 0,
            cache_size_bytes: 0,
            cookies_checked_path: None,
            configured_cookies_exists: false,
            default_cookies_exists: false,
            needs_refresh: true,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Audio,
    Library,
    Lyrics,
    Streaming,
    Shortcuts,
    Plugins,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 7] = [
        SettingsTab::Appearance,
        SettingsTab::Audio,
        SettingsTab::Library,
        SettingsTab::Lyrics,
        SettingsTab::Streaming,
        SettingsTab::Shortcuts,
        SettingsTab::Plugins,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SettingsTab::Appearance => "Appearance",
            SettingsTab::Audio => "Audio",
            SettingsTab::Library => "Library",
            SettingsTab::Lyrics => "Lyrics",
            SettingsTab::Streaming => "Streaming",
            SettingsTab::Shortcuts => "Shortcuts",
            SettingsTab::Plugins => "Plugins",
        }
    }
}

pub fn render_micro_label(ui: &mut Ui, text: &str, color: Color32) {
    let font_id = egui::FontId::proportional(11.0);
    let letter_spacing = 1.32_f32; // 0.12em on 11px
    let mut total_width = 0.0_f32;
    let mut galleys = Vec::new();
    for ch in text.chars() {
        let g = ui.painter().layout_no_wrap(ch.to_string(), font_id.clone(), color);
        let w = g.size().x;
        galleys.push((g, w));
        total_width += w + letter_spacing;
    }
    if !galleys.is_empty() {
        total_width -= letter_spacing;
    }
    let (rect, resp) = ui.allocate_exact_size(vec2(total_width, 14.0), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    if ui.is_rect_visible(rect) {
        let mut x = rect.min.x;
        for (g, w) in galleys {
            let y = rect.center().y - g.size().y / 2.0;
            ui.painter().galley(egui::pos2(x, y), g, color);
            x += w + letter_spacing;
        }
    }
}

pub fn section_header(ui: &mut Ui, label: &str, theme: &Theme) {
    let palette = theme.bento_palette();
    ui.add_space(10.0);
    ui.label(
        RichText::new(label)
            .size(11.0)
            .color(palette.text_muted)
            .strong(),
    );
    ui.add_space(4.0);
}

pub fn pill_toggle_switch(ui: &mut Ui, value: &mut bool, theme: &Theme) -> egui::Response {
    let desired_size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let palette = theme.bento_palette();
        let how_on = ui.ctx().animate_bool_responsive(response.id, *value);
        let radius = rect.height() / 2.0;

        // Lift OFF capsule above card surface and draw outline on framed themes
        let bg_off = if palette.frame_border_width > 0.0 {
            palette.bg_card_hover
        } else {
            palette.bg_card
        };
        let bg_on = palette.accent;
        let r = egui::lerp(bg_off.r() as f32..=bg_on.r() as f32, how_on) as u8;
        let g = egui::lerp(bg_off.g() as f32..=bg_on.g() as f32, how_on) as u8;
        let b = egui::lerp(bg_off.b() as f32..=bg_on.b() as f32, how_on) as u8;
        let a = egui::lerp(bg_off.a() as f32..=bg_on.a() as f32, how_on) as u8;
        let bg = Color32::from_rgba_premultiplied(r, g, b, a);

        ui.painter().rect_filled(rect, Rounding::same(radius), bg);
        if how_on < 0.99 && palette.frame_border_width > 0.0 {
            ui.painter()
                .rect_stroke(rect, Rounding::same(radius), Stroke::new(1.0_f32, palette.seam));
        }

        // Knob circle
        let knob_radius = radius - 3.0;
        let knob_x = egui::lerp((rect.min.x + radius)..=(rect.max.x - radius), how_on);
        let knob_center = egui::pos2(knob_x, rect.center().y);
        let knob_color = if *value {
            contrast_text_for(palette.accent)
        } else {
            palette.text_secondary
        };

        ui.painter().circle_filled(knob_center, knob_radius, knob_color);
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

pub fn setting_row_card<R>(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    subtitle: &str,
    content_fn: impl FnOnce(&mut Ui) -> R,
) -> R {
    let palette = theme.bento_palette();
    let frame_stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };
    let frame = Frame::none()
        .fill(palette.bg_card)
        .stroke(frame_stroke)
        .rounding(Rounding::same(palette.card_rounding))
        .inner_margin(Margin {
            left: 18.0,
            right: 18.0,
            top: 14.0,
            bottom: 14.0,
        });

    frame
        .show(ui, |ui| {
            let total_width = ui.available_width();
            ui.horizontal(|ui| {
                let right_reserved = 420.0_f32.min(total_width * 0.55);
                let text_width = (total_width - right_reserved).max(180.0);

                ui.allocate_ui_with_layout(
                    vec2(text_width, 0.0),
                    Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.label(
                            RichText::new(title)
                                .size(13.5)
                                .strong()
                                .color(palette.text_primary),
                        );
                        if !subtitle.is_empty() {
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(subtitle)
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                )
                                .wrap(),
                            );
                        }
                    },
                );

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    content_fn(ui)
                })
                .inner
            })
            .inner
        })
        .inner
}

pub fn segmented_pill_group(
    ui: &mut Ui,
    options: &[(&str, &str)],
    current: &mut String,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    let palette = theme.bento_palette();

    let group_rounding = if palette.frame_border_width > 0.0 {
        Rounding::same(palette.button_rounding)
    } else {
        Rounding::same(999.0)
    };
    let group_stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };

    Frame::none()
        .fill(palette.bg_sidebar)
        .stroke(group_stroke)
        .rounding(group_rounding)
        .inner_margin(Margin::same(2.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            ui.horizontal(|ui| {
                for (val, label) in options {
                    let is_selected = current.as_str() == *val;
                    let (bg, text_color) = if is_selected {
                        (palette.chip_active_bg, palette.chip_active_fg)
                    } else {
                        (Color32::TRANSPARENT, palette.text_secondary)
                    };

                    let btn_padding = vec2(11.0, 5.0);
                    let font_id = theme.ui_font(11.5);
                    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, text_color);
                    let desired_size = galley.size() + btn_padding * 2.0;
                    let (rect, mut resp) = ui.allocate_exact_size(desired_size, egui::Sense::click());

                    if resp.clicked() && !is_selected {
                        *current = val.to_string();
                        resp.mark_changed();
                        changed = true;
                    }

                    if ui.is_rect_visible(rect) {
                        let fill = if is_selected {
                            bg
                        } else if resp.hovered() {
                            palette.bg_card_hover
                        } else {
                            Color32::TRANSPARENT
                        };
                        if fill != Color32::TRANSPARENT {
                            ui.painter().rect_filled(rect, group_rounding, fill);
                        }
                        let text_pos = egui::pos2(
                            rect.min.x + btn_padding.x,
                            rect.center().y - galley.size().y / 2.0,
                        );
                        ui.painter().galley(text_pos, galley, text_color);
                    }

                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }
            });
        });

    changed
}

pub fn kbd_badge(ui: &mut Ui, key: &str, theme: &Theme) {
    let palette = theme.bento_palette();
    let mut parts: Vec<&str> = key.split('+').map(|s| s.trim()).collect();
    if ui.layout().main_dir() == egui::Direction::RightToLeft {
        parts.reverse();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new("+").size(11.0).color(palette.text_muted));
            }
            let font_id = egui::FontId::monospace(11.5);
            let text_color = palette.text_primary;
            let galley = ui.painter().layout_no_wrap(part.to_string(), font_id, text_color);
            let pad = vec2(8.0, 4.0);
            let size = vec2((galley.size().x + pad.x * 2.0).max(24.0), 22.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().rect_filled(rect, Rounding::same(5.0), palette.bg_sidebar);
                let text_pos = egui::pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                );
                ui.painter().galley(text_pos, galley, text_color);
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    on_rescan: &mut bool,
    on_add_folder: &mut bool,
    on_theme_changed: &mut bool,
    db: Option<&crate::library::db::Database>,
    on_refresh_library: Option<&mut bool>,
    updater: Option<&mut crate::updater::UpdaterController>,
    custom_themes: &[Theme],
    on_reload_themes: &mut bool,
    output_status: Option<&crate::audio::OutputStatus>,
    plugin_manager: Option<&mut crate::plugins::PluginManager>,
    on_reload_plugins: Option<&mut bool>,
) {
    let old_cfg = cfg.clone();
    let palette = theme.bento_palette();

    ScrollArea::vertical()
        .id_salt("settings_view_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

            // 1. Header Layout
            // Top micro-label PREFERENCES (11px, uppercase, letter-spacing 0.12em, palette.text_muted)
            render_micro_label(ui, "PREFERENCES", palette.text_muted);
            ui.add_space(1.0);

            // Large Settings heading (28px, bold, palette.text_primary)
            ui.label(
                RichText::new("Settings")
                    .size(28.0)
                    .color(palette.text_primary)
                    .strong(),
            );
            ui.add_space(12.0);

            // 2. Horizontal pill tab bar
            let tab_id = egui::Id::new("eclipse_settings_active_tab");
            let prev_tab_id = egui::Id::new("eclipse_settings_prev_tab");
            let streaming_cache_id = egui::Id::new("settings_streaming_tab_cache");
            let mut current_tab = ui
                .ctx()
                .data_mut(|d| *d.get_temp_mut_or_insert_with(tab_id, SettingsTab::default));
            let prev_tab: Option<SettingsTab> = ui.ctx().data(|d| d.get_temp(prev_tab_id));

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for tab in SettingsTab::ALL {
                    let is_active = current_tab == tab;
                    let text_color = if is_active {
                        if palette.frame_border_width > 0.0 {
                            palette.chip_active_fg
                        } else {
                            palette.text_primary
                        }
                    } else {
                        palette.text_secondary
                    };

                    let font_id = theme.ui_font(12.5);
                    let galley = ui.painter().layout_no_wrap(tab.label().to_string(), font_id, text_color);
                    let pad = vec2(16.0, 7.0);
                    let desired_size = vec2(galley.size().x + pad.x * 2.0, 32.0);
                    let (rect, resp) = ui.allocate_exact_size(desired_size, egui::Sense::click());

                    if resp.clicked() {
                        current_tab = tab;
                        ui.ctx().data_mut(|d| d.insert_temp(tab_id, tab));
                    }

                    let tab_rounding = if palette.frame_border_width > 0.0 {
                        Rounding::same(palette.button_rounding)
                    } else {
                        Rounding::same(999.0)
                    };
                    if ui.is_rect_visible(rect) {
                        if is_active {
                            let fill = if palette.frame_border_width > 0.0 {
                                palette.chip_active_bg
                            } else {
                                palette.accent_soft
                            };
                            ui.painter().rect_filled(rect, tab_rounding, fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, tab_rounding, palette.bg_card_hover);
                        }

                        let text_pos = egui::pos2(
                            rect.center().x - galley.size().x / 2.0,
                            rect.center().y - galley.size().y / 2.0,
                        );
                        ui.painter().galley(text_pos, galley, text_color);
                    }

                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }
            });

            ui.add_space(8.0);

            if current_tab == SettingsTab::Streaming && prev_tab != Some(SettingsTab::Streaming) {
                ui.ctx().data_mut(|d| {
                    let entry = d.get_temp_mut_or_insert_with(streaming_cache_id, StreamingTabCache::default);
                    entry.needs_refresh = true;
                });
            }
            if current_tab != SettingsTab::Shortcuts {
                clear_shortcut_capture_state(ui.ctx());
            }
            ui.ctx().data_mut(|d| d.insert_temp(prev_tab_id, current_tab));

            // 3. Tab Contents
            match current_tab {
                SettingsTab::Appearance => {
                    render_appearance_tab(
                        ui,
                        cfg,
                        theme,
                        on_theme_changed,
                        updater,
                        custom_themes,
                        on_reload_themes,
                        plugin_manager.as_deref(),
                    );
                }
                SettingsTab::Audio => {
                    render_audio_tab(ui, cfg, theme, output_status, plugin_manager);
                }
                SettingsTab::Library => {
                    render_library_tab(ui, cfg, theme, on_rescan, on_add_folder, db, on_refresh_library);
                }
                SettingsTab::Lyrics => {
                    render_lyrics_tab(ui, cfg, theme);
                }
                SettingsTab::Streaming => {
                    render_streaming_tab(ui, cfg, theme, db, on_refresh_library);
                }
                SettingsTab::Shortcuts => {
                    render_shortcuts_tab(ui, cfg, theme);
                }
                SettingsTab::Plugins => {
                    if let (Some(pm), Some(reload_plugins)) = (plugin_manager, on_reload_plugins) {
                        crate::ui::views::plugins::render_plugins_tab(
                            ui,
                            cfg,
                            theme,
                            db,
                            pm,
                            on_theme_changed,
                            reload_plugins,
                        );
                    }
                }
            }
        });

    // Auto-save and sync top-level fields immediately upon modification
    if *cfg != old_cfg {
        cfg.scan_on_startup = cfg.library.scan_on_startup;
        cfg.music_folders = cfg.library.music_folders.clone();
        cfg.normalize();
        let _ = cfg.save();
    }
}

fn render_theme_preset_card(
    ui: &mut Ui,
    preset: &Theme,
    is_active: bool,
    active_accent: Color32,
    badge_text: Option<&str>,
) -> egui::Response {
    let card_size = vec2(168.0, 66.0);
    let (rect, resp) = ui.allocate_exact_size(card_size, egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let r = Rounding::same(preset.card_rounding.min(8.0));
    let bg = if resp.hovered() {
        preset.surface_hover
    } else {
        preset.bg_canvas
    };
    let stroke = if is_active {
        Stroke::new(2.0_f32, active_accent)
    } else {
        Stroke::new(1.0_f32, preset.border_frame)
    };
    ui.painter().rect_filled(rect, r, bg);
    ui.painter().rect_stroke(rect, r, stroke);

    let swatches = [
        preset.bg_canvas,
        preset.bg_player_bar,
        preset.accent,
        preset.text_primary,
    ];
    for (idx, col) in swatches.iter().enumerate() {
        let sw_rect = Rect::from_min_size(
            egui::pos2(rect.min.x + 10.0 + idx as f32 * 18.0, rect.min.y + 10.0),
            vec2(14.0, 14.0),
        );
        ui.painter().rect_filled(sw_rect, Rounding::same(preset.button_rounding.min(3.0)), *col);
        ui.painter().rect_stroke(
            sw_rect,
            Rounding::same(preset.button_rounding.min(3.0)),
            Stroke::new(1.0_f32, preset.border_frame),
        );
    }

    if let Some(badge) = badge_text {
        let badge_w = (badge.len() as f32 * 6.5 + 10.0).max(26.0);
        let badge_rect = Rect::from_min_size(
            egui::pos2(rect.max.x - badge_w - 10.0, rect.min.y + 9.0),
            vec2(badge_w, 15.0),
        );
        ui.painter().rect_filled(
            badge_rect,
            Rounding::same(preset.button_rounding.min(4.0)),
            preset.accent_muted,
        );
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            badge,
            egui::FontId::monospace(9.5),
            contrast_text_for(preset.accent_muted),
        );
    }

    let label_clip = rect.shrink2(vec2(8.0, 0.0));
    ui.painter().with_clip_rect(label_clip).text(
        egui::pos2(rect.min.x + 10.0, rect.max.y - 18.0),
        egui::Align2::LEFT_CENTER,
        &preset.name,
        preset.ui_font(12.0),
        preset.text_primary,
    );

    resp
}

#[allow(clippy::too_many_arguments)]
fn render_appearance_tab(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    on_theme_changed: &mut bool,
    updater: Option<&mut crate::updater::UpdaterController>,
    custom_themes: &[Theme],
    on_reload_themes: &mut bool,
    plugin_manager: Option<&crate::plugins::PluginManager>,
) {
    let palette = theme.bento_palette();
    section_header(ui, "THEMES", theme);

    let all_themes = Theme::all_themes(custom_themes);
    let card_stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };
    Frame::none()
        .fill(palette.bg_card)
        .stroke(card_stroke)
        .rounding(Rounding::same(palette.card_rounding))
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Theme Presets & Custom TOML")
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new("Select a built-in theme or drop .toml files into your themes folder.")
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    if dark_pill_button(ui, "Reload Themes", Some(Icon::Refresh)).clicked() {
                        *on_reload_themes = true;
                    }
                    if dark_pill_button(ui, "Themes Folder", Some(Icon::Folder)).clicked() {
                        let dir = Theme::themes_dir();
                        crate::ui::file_ops::reveal_in_file_explorer(&dir);
                    }
                });
            });

            ui.add_space(10.0);

            let has_active_plugin_theme = cfg.plugins.active_theme_plugin_id.is_some();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for preset in &all_themes {
                    let is_active = !has_active_plugin_theme
                        && (theme.name.eq_ignore_ascii_case(&preset.name)
                            || (Theme::is_eclipse_dark_name(&cfg.theme)
                                && Theme::is_eclipse_dark_name(&preset.name)));
                    let badge = preset.supports_cli_mode.then_some("CLI");
                    if render_theme_preset_card(ui, preset, is_active, palette.accent, badge)
                        .clicked()
                    {
                        cfg.set_theme(preset.name.clone());
                        *on_theme_changed = true;
                    }
                }
            });

            if let Some(pm) = plugin_manager {
                let community_themes = pm.enabled_theme_plugins();
                if !community_themes.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Community Themes")
                            .size(12.5)
                            .strong()
                            .color(palette.text_secondary),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        for (plugin, plugin_theme) in community_themes {
                            let is_active = cfg
                                .plugins
                                .active_theme_plugin_id
                                .as_deref()
                                .is_some_and(|id| id.eq_ignore_ascii_case(&plugin.id));
                            if render_theme_preset_card(
                                ui,
                                plugin_theme,
                                is_active,
                                palette.accent,
                                Some("PLUGIN"),
                            )
                            .clicked()
                            {
                                cfg.set_theme_plugin(plugin.id.clone());
                                *on_theme_changed = true;
                            }
                        }
                    });
                }
            }
        });

    section_header(ui, "PALETTE & GLASS", theme);

    // 2. Accent color swatches
    setting_row_card(
        ui,
        theme,
        "Accent color",
        "Signature glow accent color throughout the UI.",
        |ui| {
            let presets = [
                ("Violet (Signature)", [179, 136, 255]),
                ("Amber (Warm)", [255, 178, 92]),
                ("Cyan", [100, 181, 246]),
                ("Emerald", [105, 240, 174]),
                ("Coral", [255, 82, 82]),
            ];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                for (name, rgb) in &presets {
                    let c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
                    if resp.clicked() {
                        cfg.set_accent_color(*rgb);
                        *on_theme_changed = true;
                    }
                    if ui.is_rect_visible(rect) {
                        let palette = theme.bento_palette();
                        ui.painter().rect_filled(rect, Rounding::same(12.0), c);
                        if cfg.accent_color == *rgb {
                            ui.painter().rect_stroke(
                                rect.expand(2.0),
                                Rounding::same(14.0),
                                Stroke::new(2.0_f32, palette.text_primary),
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_stroke(
                                rect.expand(1.0),
                                Rounding::same(13.0),
                                Stroke::new(1.0_f32, palette.accent_soft),
                            );
                        }
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let _ = resp.on_hover_text(*name);
                }
            });
        },
    );

    // 3. Glass opacity
    setting_row_card(
        ui,
        theme,
        "Glass opacity",
        "Frosted background translucency and depth.",
        |ui| {
            ui.horizontal(|ui| {
                let mut opacity = cfg.appearance.glass_opacity;
                if ui
                    .add(
                        egui::Slider::new(&mut opacity, 0.50..=1.00)
                            .step_by(0.05)
                            .show_value(false),
                    )
                    .changed()
                {
                    cfg.set_glass_opacity(opacity);
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.0}%", cfg.appearance.glass_opacity * 100.0))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    section_header(ui, "LAYOUT & NAVIGATION", theme);

    // Keep playing when closed (System Tray background playback)
    setting_row_card(
        ui,
        theme,
        "Keep playing when closed",
        "Minimize to system tray so music continues playing in the background when the window is closed.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.close_to_tray, theme);
        },
    );

    // 4. Compact sidebar
    setting_row_card(
        ui,
        theme,
        "Compact sidebar",
        "Icon-only navigation mode for maximum music canvas space.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.compact_sidebar, theme);
        },
    );

    // 5. Show spectrum by default
    setting_row_card(
        ui,
        theme,
        "Show spectrum by default",
        "Always render real-time audio FFT bars on playerbar and cards.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.show_spectrum_default, theme);
        },
    );

    // 6. ASCII Overlay
    setting_row_card(
        ui,
        theme,
        "ASCII overlay",
        "Theme-aware dithered eclipse, subtle reticle, real-FFT ASCII spectrum, and seam divider.",
        |ui| {
            let options = [("off", "Off"), ("subtle", "Subtle")];
            let mut cur_ascii = cfg.appearance.ascii_style.as_str().to_string();
            if segmented_pill_group(ui, &options, &mut cur_ascii, theme) {
                cfg.appearance.ascii_style = crate::config::AsciiStyle::from_str_value(&cur_ascii);
            }
        },
    );

    section_header(ui, "CHARACTER OVERLAY (CORNER PNG)", theme);

    setting_row_card(
        ui,
        theme,
        "Enable character overlay",
        "Render a corner transparent PNG above the dim scrim (separate from full-screen wallpaper).",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.overlay_enabled, theme);
        },
    );

    setting_row_card(
        ui,
        theme,
        "Show overlay in Full UI Mode",
        "Keep the overlay artwork visible outside CLI Mode.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.overlay_in_full_ui, theme);
        },
    );

    let overlay_sub = cfg
        .appearance
        .overlay_image_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| format!("Selected: {n}"))
        .unwrap_or_else(|| "No overlay image selected.".to_string());
    setting_row_card(ui, theme, "Overlay image", &overlay_sub, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            if cfg.appearance.overlay_image_path.is_some()
                && dark_pill_button(ui, "Clear", Some(Icon::Close)).clicked()
            {
                cfg.appearance.overlay_image_path = None;
            }
            if dark_pill_button(ui, "Choose Image...", Some(Icon::Folder)).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Images", &["png", "webp", "jpg", "jpeg"])
                    .pick_file()
                {
                    cfg.appearance.overlay_image_path = Some(path);
                    cfg.appearance.overlay_enabled = true;
                }
            }
        });
    });

    setting_row_card(
        ui,
        theme,
        "Overlay opacity",
        "Transparency of the overlay artwork.",
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.appearance.overlay_opacity, 0.10..=1.00)
                        .step_by(0.05)
                        .show_value(false),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.0}%", cfg.appearance.overlay_opacity * 100.0))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    setting_row_card(
        ui,
        theme,
        "Overlay scale",
        "Display scale multiplier for the overlay artwork.",
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.appearance.overlay_scale, 0.25..=2.00)
                        .step_by(0.05)
                        .show_value(false),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.2}x", cfg.appearance.overlay_scale))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    setting_row_card(
        ui,
        theme,
        "Overlay anchor",
        "Corner or center placement inside the canvas.",
        |ui| {
            let options = [
                ("BottomRight", "Bottom Right"),
                ("BottomLeft", "Bottom Left"),
                ("Center", "Center"),
            ];
            let mut cur_anchor = cfg.appearance.overlay_anchor.as_str().to_string();
            if segmented_pill_group(ui, &options, &mut cur_anchor, theme) {
                cfg.appearance.overlay_anchor =
                    crate::config::OverlayAnchor::from_str_value(&cur_anchor);
                cfg.appearance.overlay_pos_x = None;
                cfg.appearance.overlay_pos_y = None;
            }
        },
    );

    section_header(ui, "CLI BACKGROUND WALLPAPER", theme);

    setting_row_card(
        ui,
        theme,
        "Enable CLI wallpaper",
        "Render a background image behind CLI Mode lyrics with an adjustable dark scrim.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.appearance.cli_wallpaper_enabled, theme);
        },
    );

    let wallpaper_sub = cfg
        .appearance
        .cli_wallpaper_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| format!("Selected: {n}"))
        .unwrap_or_else(|| "No wallpaper image selected.".to_string());
    setting_row_card(ui, theme, "Wallpaper image", &wallpaper_sub, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            if cfg.appearance.cli_wallpaper_path.is_some()
                && dark_pill_button(ui, "Clear", Some(Icon::Close)).clicked()
            {
                cfg.appearance.cli_wallpaper_path = None;
            }
            if dark_pill_button(ui, "Choose Image...", Some(Icon::Folder)).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Images", &["png", "webp", "jpg", "jpeg"])
                    .pick_file()
                {
                    cfg.appearance.cli_wallpaper_path = Some(path);
                    cfg.appearance.cli_wallpaper_enabled = true;
                }
            }
        });
    });

    setting_row_card(
        ui,
        theme,
        "Background dim",
        "Dark scrim opacity over the wallpaper to keep lyrics legible.",
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.appearance.cli_wallpaper_dim, 0.00..=0.90)
                        .step_by(0.05)
                        .show_value(false),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.0}%", cfg.appearance.cli_wallpaper_dim * 100.0))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    setting_row_card(
        ui,
        theme,
        "Fit mode",
        "Scale behavior for different window aspect ratios.",
        |ui| {
            let options = [("Cover", "Cover"), ("Contain", "Contain")];
            let mut cur_fit = cfg.appearance.cli_wallpaper_fit.as_str().to_string();
            if segmented_pill_group(ui, &options, &mut cur_fit, theme) {
                cfg.appearance.cli_wallpaper_fit =
                    crate::config::WallpaperFit::from_str_value(&cur_fit);
            }
        },
    );

    section_header(ui, "TERMINAL THEME COLORS", theme);

    setting_row_card(
        ui,
        theme,
        "Terminal color overrides",
        "Customize Crimson Terminal & CLI canvas, player bar, accent, 1px borders, and text.",
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                color_picker_chip(ui, "Canvas", &mut cfg.appearance.terminal_colors.canvas_bg, theme.bg_cli_canvas, theme);
                color_picker_chip(ui, "Player Bar", &mut cfg.appearance.terminal_colors.player_bar_bg, theme.bg_player_bar, theme);
                color_picker_chip(ui, "Accent", &mut cfg.appearance.terminal_colors.accent, theme.accent, theme);
                color_picker_chip(ui, "Border", &mut cfg.appearance.terminal_colors.border, theme.border_frame, theme);
                color_picker_chip(ui, "Text", &mut cfg.appearance.terminal_colors.text_primary, theme.text_primary, theme);
                if !cfg.appearance.terminal_colors.is_empty()
                    && dark_pill_button(ui, "Reset Defaults", Some(Icon::Refresh)).clicked()
                {
                    cfg.appearance.terminal_colors = Default::default();
                }
            });
        },
    );

    section_header(ui, "FULLSCREEN", theme);

    setting_row_card(
        ui,
        theme,
        "Auto-hide top buttons",
        "Hide Fullscreen top-right controls until you hover the top-right corner (Esc, C, and R remain active).",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.fullscreen.auto_hide_top_controls, theme);
        },
    );

    section_header(ui, "UPDATES", theme);

    setting_row_card(
        ui,
        theme,
        "Check for updates on startup",
        "Silently check GitHub Releases for new Eclipse versions when launching.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.check_for_updates_on_startup, theme);
        },
    );

    if let Some(upd) = updater {
        let mode_label = upd.mode.label();
        let status_line = match &upd.state {
            crate::updater::UpdateState::Idle => {
                format!("Current version: v{}", crate::updater::CURRENT_VERSION)
            }
            crate::updater::UpdateState::Checking => {
                format!("v{} — Checking for updates...", crate::updater::CURRENT_VERSION)
            }
            crate::updater::UpdateState::UpToDate => {
                format!("v{} — Up to date", crate::updater::CURRENT_VERSION)
            }
            crate::updater::UpdateState::UpdateAvailable { version, .. } => {
                format!("v{} — Update v{version} available", crate::updater::CURRENT_VERSION)
            }
            crate::updater::UpdateState::Downloading { version, progress_pct } => {
                format!("Downloading v{version} ({progress_pct}%)...")
            }
            crate::updater::UpdateState::Verifying { version } => {
                format!("Verifying v{version} checksum...")
            }
            crate::updater::UpdateState::ReadyToRestart { version, .. } => {
                format!("Update v{version} ready to install")
            }
            crate::updater::UpdateState::Error(err) => {
                format!("v{} — {err}", crate::updater::CURRENT_VERSION)
            }
        };
        let is_checking = matches!(upd.state, crate::updater::UpdateState::Checking);
        let has_actionable_update = matches!(
            upd.state,
            crate::updater::UpdateState::UpdateAvailable { .. }
                | crate::updater::UpdateState::Downloading { .. }
                | crate::updater::UpdateState::Verifying { .. }
                | crate::updater::UpdateState::ReadyToRestart { .. }
        );
        setting_row_card(ui, theme, "Software updates", &status_line, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                let btn_label = if has_actionable_update {
                    "View Update"
                } else if is_checking {
                    "Checking..."
                } else {
                    "Check for Updates"
                };
                if ui
                    .add_enabled_ui(!is_checking, |ui| {
                        dark_pill_button(ui, btn_label, Some(Icon::Refresh))
                    })
                    .inner
                    .clicked()
                {
                    if has_actionable_update {
                        upd.show_modal = true;
                        upd.modal_opened_frame = Some(ui.ctx().cumulative_pass_nr());
                    } else {
                        upd.check_for_updates(Some(ui.ctx().clone()), false);
                    }
                }
                let palette = theme.bento_palette();
                pill_badge(ui, mode_label, palette.bg_sidebar, palette.text_secondary);
            });
        });
    }

    // 6. Quit Application
    setting_row_card(
        ui,
        theme,
        "Quit Application",
        "Completely close Eclipse and stop background playback (or press Ctrl+Q).",
        |ui| {
            let palette = theme.bento_palette();
            let btn = egui::Button::new(
                RichText::new("Exit Eclipse")
                    .color(Color32::from_rgb(239, 68, 68))
                    .size(12.0),
            )
            .fill(palette.bg_sidebar)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(6.0));
            if ui.add(btn).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        },
    );
}

fn render_audio_tab(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    output_status: Option<&crate::audio::OutputStatus>,
    plugin_manager: Option<&mut crate::plugins::PluginManager>,
) {
    let devices_id = egui::Id::new("eclipse_cached_output_devices");
    let devices = ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_insert_with(devices_id, crate::config::list_output_devices)
            .clone()
    });
    let palette = theme.bento_palette();

    // SECTION 1: OUTPUT
    section_header(ui, "OUTPUT", theme);

    // 1. Output device (with refresh button & System Default option)
    setting_row_card(
        ui,
        theme,
        "Output device",
        "Select render endpoint; click Refresh after plugging in a DAC or headphones.",
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                let current_label = cfg.audio.display_output_device().to_string();
                let combo_width = (ui.available_width() - 60.0).clamp(200.0, 340.0);
                egui::ComboBox::from_id_salt("settings_audio_output_device")
                    .width(combo_width)
                    .selected_text(RichText::new(&current_label).color(theme.text_primary))
                    .show_ui(ui, |ui| {
                        let is_def = cfg.audio.resolved_output_device().is_none();
                        if ui
                            .selectable_label(is_def, RichText::new("System Default").color(theme.text_primary))
                            .clicked()
                        {
                            cfg.audio.set_output_device(None);
                        }
                        for dev in &devices {
                            let is_sel = cfg.audio.resolved_output_device() == Some(dev.name.as_str());
                            let label = if dev.is_default {
                                format!("{} (Default)", dev.name)
                            } else {
                                dev.name.clone()
                            };
                            if ui
                                .selectable_label(is_sel, RichText::new(label).color(theme.text_primary))
                                .clicked()
                            {
                                cfg.audio.set_output_device(Some(dev.name.clone()));
                            }
                        }
                    });
                if dark_pill_button(ui, "Refresh", Some(Icon::Refresh)).clicked() {
                    let fresh = crate::config::list_output_devices();
                    ui.ctx().data_mut(|d| d.insert_temp(devices_id, fresh));
                }
            });
        },
    );

    // 2. WASAPI Exclusive Mode (Bit-Perfect)
    setting_row_card(
        ui,
        theme,
        "WASAPI Exclusive (Bit-Perfect)",
        "Bypass Windows mixer for direct DAC hardware output at native sample rate.",
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                let mut excl = cfg.audio.is_exclusive_enabled();
                ui.add_enabled_ui(cfg!(target_os = "windows"), |ui| {
                    if pill_toggle_switch(ui, &mut excl, theme).changed() {
                        cfg.audio.set_exclusive_enabled(excl);
                    }
                });
                if let Some(st) = output_status {
                    let pill_bg = if st.exclusive_active {
                        palette.accent
                    } else {
                        palette.bg_sidebar
                    };
                    let pill_fg = if st.exclusive_active {
                        contrast_text_for(pill_bg)
                    } else {
                        palette.text_secondary
                    };
                    pill_badge(ui, &st.status_pill_label(), pill_bg, pill_fg);
                }
            });
        },
    );

    // SECTION 2: TRANSITIONS
    section_header(ui, "TRANSITIONS", theme);

    // 4. Gapless playback
    setting_row_card(
        ui,
        theme,
        "Gapless playback",
        "Seamless joins between consecutive tracks (live albums, DJ mixes).",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.audio.gapless_playback, theme);
        },
    );

    // 5. Crossfade
    setting_row_card(
        ui,
        theme,
        "Crossfade",
        "Equal-power crossfade between tracks (0 = true gapless).",
        |ui| {
            ui.horizontal(|ui| {
                cfg.audio.crossfade_sec = cfg.audio.crossfade_sec.clamp(0.0, 8.0);
                ui.add(
                    egui::Slider::new(&mut cfg.audio.crossfade_sec, 0.0..=8.0)
                        .step_by(0.5)
                        .show_value(false),
                );
                ui.add_space(8.0);
                let cf_label = if cfg.audio.crossfade_sec <= 0.01 {
                    "Off (Gapless)".to_string()
                } else {
                    format!("{:.1} s", cfg.audio.crossfade_sec)
                };
                ui.label(
                    RichText::new(cf_label)
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    // 5b. Skip crossfade for consecutive same-album tracks
    setting_row_card(
        ui,
        theme,
        "Preserve album transitions",
        "Skip crossfade and keep true gapless joins for consecutive tracks from the same album.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.audio.crossfade_skip_same_album, theme);
        },
    );

    // 6. Fade on pause / resume
    setting_row_card(
        ui,
        theme,
        "Fade on pause / resume",
        "Click-free soft fades.",
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.audio.fade_pause_resume_ms, 0..=500)
                        .step_by(10.0)
                        .show_value(false),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:>3} ms", cfg.audio.fade_pause_resume_ms))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    // SECTION 3: LOUDNESS
    section_header(ui, "LOUDNESS", theme);

    // 7. Volume leveling
    setting_row_card(
        ui,
        theme,
        "Volume leveling",
        "ReplayGain loudness normalization read from file tags.",
        |ui| {
            let options = [
                ("off", "Off"),
                ("rg_track", "RG Track"),
                ("rg_album", "RG Album"),
            ];
            segmented_pill_group(ui, &options, &mut cfg.audio.volume_leveling, theme);
        },
    );

    // SECTION 4: DSP PLUGINS
    section_header(ui, "DSP PLUGINS", theme);
    let active_dsp_count = plugin_manager
        .as_deref()
        .map(|pm| pm.active_dsp_count(cfg))
        .unwrap_or(cfg.plugins.active_dsp_plugin_ids.len());
    setting_row_card(
        ui,
        theme,
        "Bypass All DSP Plugins",
        "Instant lock-free safety bypass for all declarative and native audio DSP plugins.",
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                let (badge_label, badge_bg, badge_fg) = if cfg.plugins.dsp_bypass_all {
                    ("Bypassed".to_string(), palette.bg_sidebar, palette.text_muted)
                } else if active_dsp_count > 0 {
                    (
                        format!("{active_dsp_count} Active"),
                        palette.accent,
                        contrast_text_for(palette.accent),
                    )
                } else {
                    ("None active".to_string(), palette.bg_sidebar, palette.text_secondary)
                };
                pill_badge(ui, &badge_label, badge_bg, badge_fg);
                if pill_toggle_switch(ui, &mut cfg.plugins.dsp_bypass_all, theme).changed() {
                    if let Some(pm) = plugin_manager {
                        pm.set_dsp_bypass_all(cfg.plugins.dsp_bypass_all);
                    }
                }
            });
        },
    );
}

fn render_library_tab(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    on_rescan: &mut bool,
    on_add_folder: &mut bool,
    db: Option<&crate::library::db::Database>,
    on_refresh_library: Option<&mut bool>,
) {
    section_header(ui, "MONITORED FOLDERS", theme);

    // 1. Monitored Folders Card
    let palette = theme.bento_palette();
    Frame::none()
        .fill(palette.bg_card)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin {
            left: 18.0,
            right: 18.0,
            top: 14.0,
            bottom: 14.0,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Music folders")
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Eclipse scans these directories for lossless and compressed audio.",
                        )
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                });

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    let (add_rect, add_resp) =
                        ui.allocate_exact_size(vec2(110.0, 28.0), egui::Sense::click());
                    let add_bg = if add_resp.hovered() {
                        palette.bg_card_hover
                    } else {
                        palette.bg_sidebar
                    };
                    ui.painter().rect_filled(add_rect, Rounding::same(6.0), add_bg);
                    let icon_r = Rect::from_center_size(
                        egui::pos2(add_rect.min.x + 14.0, add_rect.center().y),
                        vec2(11.0, 11.0),
                    );
                    let add_fg = readable_accent_fg(palette.accent, add_bg);
                    paint_icon(ui.painter(), Icon::Plus, icon_r, add_fg);
                    ui.painter().text(
                        egui::pos2(add_rect.min.x + 26.0, add_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Add Folder",
                        egui::FontId::proportional(11.5),
                        add_fg,
                    );
                    if add_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if add_resp.clicked() {
                        *on_add_folder = true;
                    }
                });
            });

            ui.add_space(10.0);

            let mut to_remove = None;
            if cfg.music_folders.is_empty() {
                ui.label(
                    RichText::new("No monitored folders configured.")
                        .size(12.0)
                        .color(palette.text_muted)
                        .italics(),
                );
            } else {
                for (i, folder) in cfg.music_folders.iter().enumerate() {
                    let folder_exists = std::path::Path::new(folder).exists();
                    ui.horizontal(|ui| {
                        render_icon(
                            ui,
                            Icon::Folder,
                            14.0,
                            if folder_exists {
                                readable_accent_fg(palette.accent, palette.bg_card)
                            } else {
                                Color32::from_rgb(255, 170, 60)
                            },
                        );
                        ui.add_space(4.0);
                        let reserve_w = if folder_exists { 34.0 } else { 134.0 };
                        let path_w = (ui.available_width() - reserve_w).max(80.0);
                        ui.allocate_ui_with_layout(
                            vec2(path_w, 20.0),
                            Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_clip_rect(ui.max_rect());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(folder)
                                            .size(12.5)
                                            .color(if folder_exists {
                                                palette.text_primary
                                            } else {
                                                palette.text_muted
                                            }),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(folder);
                            },
                        );

                        if !folder_exists {
                            ui.add_space(4.0);
                            let tag_bg = Color32::from_rgba_premultiplied(255, 170, 60, 32);
                            let tag_text = Color32::from_rgb(255, 180, 80);
                            egui::Frame::none()
                                .fill(tag_bg)
                                .rounding(Rounding::same(4.0))
                                .inner_margin(Margin::symmetric(5.0, 2.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Missing / Moved")
                                            .size(10.0)
                                            .color(tag_text)
                                            .strong(),
                                    );
                                })
                                .response
                                .on_hover_text("This folder does not exist on disk. Click (X) to remove it from Eclipse.");
                        }

                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, Icon::Close, 11.0, palette.text_muted)
                                .on_hover_text("Remove Folder")
                                .clicked()
                            {
                                to_remove = Some(i);
                            }
                        });
                    });
                    if i + 1 < cfg.music_folders.len() {
                        ui.add_space(4.0);
                    }
                }
            }

            if let Some(idx) = to_remove {
                let removed_folder = cfg.music_folders.remove(idx);
                cfg.library.music_folders = cfg.music_folders.clone();
                let _ = cfg.save();
                if let Some(db_ref) = db {
                    let remaining: Vec<std::path::PathBuf> = cfg
                        .music_folders
                        .iter()
                        .map(std::path::PathBuf::from)
                        .collect();
                    let _ = db_ref.prune_tracks_in_folder(&removed_folder, &remaining);
                    if let Some(on_refresh) = on_refresh_library {
                        *on_refresh = true;
                    }
                }
            }

            ui.add_space(12.0);

            let (scan_rect, scan_resp) =
                ui.allocate_exact_size(vec2(190.0, 30.0), egui::Sense::click());
            let scan_bg = if scan_resp.hovered() {
                palette.bg_card_hover
            } else {
                palette.bg_sidebar
            };
            ui.painter()
                .rect_filled(scan_rect, Rounding::same(6.0), scan_bg);
            let scan_icon_r = Rect::from_center_size(
                egui::pos2(scan_rect.min.x + 16.0, scan_rect.center().y),
                vec2(12.0, 12.0),
            );
            let scan_fg = readable_accent_fg(palette.accent, scan_bg);
            paint_icon(ui.painter(), Icon::Refresh, scan_icon_r, scan_fg);
            ui.painter().text(
                egui::pos2(scan_rect.min.x + 30.0, scan_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Rescan Library Now",
                egui::FontId::proportional(12.0),
                scan_fg,
            );
            if scan_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if scan_resp.clicked() {
                *on_rescan = true;
            }
        });

    section_header(ui, "SCANNING PREFERENCES", theme);

    // 2. Scan on startup
    setting_row_card(
        ui,
        theme,
        "Scan on startup",
        "Automatically index newly added tracks when Eclipse launches.",
        |ui| {
            if pill_toggle_switch(ui, &mut cfg.library.scan_on_startup, theme).changed() {
                cfg.scan_on_startup = cfg.library.scan_on_startup;
            }
        },
    );

    // 3. Ignore short audio clips (< 15s)
    setting_row_card(
        ui,
        theme,
        "Ignore short clips (< 15s)",
        "Filter out ringtones, sound effects, and samples under 15 seconds.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.library.ignore_short_clips, theme);
        },
    );

    // 4. Write fetched genre tags back to audio files (opt-in)
    setting_row_card(
        ui,
        theme,
        "Write fetched genres into audio file tags",
        "When disabled (default), fetched genres are stored only in Eclipse's SQLite database.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.library.write_genre_tags_to_files, theme);
        },
    );
}

fn render_lyrics_tab(ui: &mut Ui, cfg: &mut AppConfig, theme: &Theme) {
    section_header(ui, "SYNCHRONIZATION & SOURCES", theme);

    // 1. Auto-fetch online lyrics from LRCLIB
    setting_row_card(
        ui,
        theme,
        "Auto-fetch from LRCLIB",
        "Query the LRCLIB open-source database for synchronized and plain lyrics.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.lyrics.auto_fetch_lrclib, theme);
        },
    );

    // 2. Save fetched .lrc files locally
    setting_row_card(
        ui,
        theme,
        "Save .lrc locally",
        "Store downloaded synchronized lyrics next to audio files for offline playback.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.lyrics.save_lrc_locally, theme);
        },
    );

    // 3. Synced lyrics auto-scroll
    setting_row_card(
        ui,
        theme,
        "Auto-scroll lyrics",
        "Automatically center and track the active singing line in Now Playing view.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.lyrics.synced_autoscroll, theme);
        },
    );

    // 4. Word-by-word timing sweep for line-only lyrics
    setting_row_card(
        ui,
        theme,
        "Word-by-word timing sweep",
        "Estimate word timings smoothly for line-synced LRC files without ELRC word tags.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.lyrics.word_sync_estimate, theme);
        },
    );

    section_header(ui, "SYNC TIMING OFFSET", theme);

    setting_row_card(
        ui,
        theme,
        "Global lyrics offset",
        "Later (-) delays lyrics; Earlier (+) advances lyrics if text feels behind audio.",
        |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Later (-)").size(10.5).color(theme.text_muted));
                    let mut val = cfg.lyrics.global_lyrics_offset_ms as f32;
                    if ui
                        .add(
                            egui::Slider::new(&mut val, -5000.0..=5000.0)
                                .step_by(50.0)
                                .show_value(false),
                        )
                        .changed()
                    {
                        cfg.lyrics.global_lyrics_offset_ms = (val.round() as i64).clamp(-5_000, 5_000);
                    }
                    ui.label(RichText::new("Earlier (+)").size(10.5).color(theme.text_muted));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("{:+} ms", cfg.lyrics.global_lyrics_offset_ms))
                            .monospace()
                            .size(12.0)
                            .color(if cfg.lyrics.global_lyrics_offset_ms != 0 {
                                theme.accent
                            } else {
                                theme.text_primary
                            }),
                    );
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for delta in [-100_i64, -50, 50, 100] {
                        let lbl = if delta > 0 {
                            format!("+{delta}ms")
                        } else {
                            format!("{delta}ms")
                        };
                        if ui.small_button(lbl).clicked() {
                            cfg.lyrics.global_lyrics_offset_ms =
                                (cfg.lyrics.global_lyrics_offset_ms + delta).clamp(-5_000, 5_000);
                        }
                    }
                    if cfg.lyrics.global_lyrics_offset_ms != 0 && ui.small_button("Reset (0ms)").clicked() {
                        cfg.lyrics.global_lyrics_offset_ms = 0;
                    }
                });
            });
        },
    );

    section_header(ui, "LYRICS COLORS", theme);

    setting_row_card(
        ui,
        theme,
        "Custom lyric colors",
        "Override spoken/active words, upcoming active-line words, and surrounding lines.",
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                color_picker_chip(ui, "Active / Spoken", &mut cfg.lyrics.lyrics_colors.active_color, theme.lyric_active, theme);
                let default_up = theme.lyric_upcoming.unwrap_or(theme.lyric_near);
                color_picker_chip(ui, "Upcoming", &mut cfg.lyrics.lyrics_colors.upcoming_color, default_up, theme);
                color_picker_chip(ui, "Inactive", &mut cfg.lyrics.lyrics_colors.inactive_color, theme.lyric_near, theme);
                if !cfg.lyrics.lyrics_colors.is_empty()
                    && dark_pill_button(ui, "Reset Defaults", Some(Icon::Refresh)).clicked()
                {
                    cfg.lyrics.lyrics_colors = Default::default();
                }
            });
        },
    );

    section_header(ui, "TYPOGRAPHY", theme);

    // 4. Lyrics font size
    setting_row_card(
        ui,
        theme,
        "Lyrics font size",
        "Typographic scale of synchronized lines in the lyric reader.",
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.lyrics.lyrics_font_size, 14.0..=28.0)
                        .step_by(1.0)
                        .show_value(false),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.0} pt", cfg.lyrics.lyrics_font_size))
                        .monospace()
                        .size(12.5)
                        .color(theme.text_primary),
                );
            });
        },
    );

    // 5. Desktop overlay lyrics in PiP mode
    setting_row_card(
        ui,
        theme,
        "Desktop overlay lyrics",
        "Display floating synchronized lyrics above the desktop in Picture-in-Picture mode.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.pip.show_desktop_lyrics, theme);
        },
    );
}

fn color_picker_chip(
    ui: &mut Ui,
    label: &str,
    slot: &mut Option<[u8; 3]>,
    fallback: Color32,
    theme: &Theme,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
        let mut rgb = slot.unwrap_or([fallback.r(), fallback.g(), fallback.b()]);
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *slot = Some(rgb);
        }
        ui.label(RichText::new(label).size(11.5).color(theme.text_secondary));
    });
}

fn render_streaming_tab(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    db: Option<&crate::library::db::Database>,
    mut on_refresh_library: Option<&mut bool>,
) {
    let cache_state_id = egui::Id::new("settings_streaming_tab_cache");

    let cache_msg_id = egui::Id::new("settings_streaming_cache_status_msg");
    let mut cache_msg: Option<String> = ui.data(|d| d.get_temp(cache_msg_id));

    let delete_msg_id = egui::Id::new("settings_streaming_delete_status_msg");
    let mut delete_msg: Option<String> = ui.data(|d| d.get_temp(delete_msg_id));

    let mut tab_cache: StreamingTabCache = ui
        .data(|d| d.get_temp(cache_state_id))
        .unwrap_or_default();

    let default_cookies_path = crate::config::app_data_dir().join("cookies.txt");

    if tab_cache.needs_refresh {
        tab_cache.stream_tracks_count = db
            .and_then(|d| d.get_stream_tracks_count().ok())
            .unwrap_or(0);
        tab_cache.cache_size_bytes = crate::streams::downloader::get_stream_cache_size();
        tab_cache.default_cookies_exists = default_cookies_path.is_file();
        tab_cache.cookies_checked_path = cfg.streaming.ytdlp_cookies_path.clone();
        tab_cache.configured_cookies_exists = cfg
            .streaming
            .ytdlp_cookies_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .is_some_and(|p| std::path::Path::new(p).is_file());
        tab_cache.needs_refresh = false;
    } else if tab_cache.cookies_checked_path != cfg.streaming.ytdlp_cookies_path {
        tab_cache.cookies_checked_path = cfg.streaming.ytdlp_cookies_path.clone();
        tab_cache.configured_cookies_exists = cfg
            .streaming
            .ytdlp_cookies_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .is_some_and(|p| std::path::Path::new(p).is_file());
    }

    let stream_tracks_count = tab_cache.stream_tracks_count;

    section_header(ui, "STREAMING ACCESS", theme);

    // Master streaming toggle (controls Stream section in sidebar)
    setting_row_card(
        ui,
        theme,
        "Experimental streaming",
        "Enable Explore view in the sidebar and stream playback.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.streaming.enable_streaming, theme);
        },
    );

    section_header(ui, "SIDEBAR INTEGRATIONS", theme);

    // 1. Show Explore in sidebar
    setting_row_card(
        ui,
        theme,
        "Explore in sidebar",
        "Display Explore & Spotify integration shortcut in the left navigation sidebar.",
        |ui| {
            pill_toggle_switch(ui, &mut cfg.streaming.show_spotify, theme);
        },
    );

    section_header(ui, "DOWNLOADS", theme);

    let configured_cookies = cfg
        .streaming
        .ytdlp_cookies_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let has_cookies_path = configured_cookies.is_some();
    let palette = theme.bento_palette();

    setting_row_card(
        ui,
        theme,
        "Cookies file (cookies.txt)",
        "Optional — only needed for YouTube bot checks. Keep outside any Git repo.",
        |ui| {
            ui.with_layout(Layout::top_down(egui::Align::RIGHT), |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);

                // Status pill + path display
                ui.horizontal(|ui| {
                    let (status_label, badge_bg, badge_fg) = if !has_cookies_path {
                        ("Not set", palette.bg_card_hover, palette.text_muted)
                    } else if tab_cache.configured_cookies_exists {
                        (
                            "Active",
                            Color32::from_rgba_unmultiplied(34, 197, 94, 28),
                            Color32::from_rgb(74, 222, 128),
                        )
                    } else {
                        (
                            "Missing",
                            Color32::from_rgba_unmultiplied(245, 158, 11, 28),
                            Color32::from_rgb(251, 191, 36),
                        )
                    };

                    pill_badge(ui, status_label, badge_bg, badge_fg);

                    let display_path = configured_cookies
                        .as_deref()
                        .unwrap_or("Not set");
                    let path_w = (ui.available_width() - 74.0).clamp(110.0, 240.0);
                    ui.add_sized(
                        vec2(path_w, 18.0),
                        egui::Label::new(
                            RichText::new(display_path)
                                .size(11.5)
                                .color(if has_cookies_path {
                                    palette.text_secondary
                                } else {
                                    palette.text_muted
                                }),
                        )
                        .truncate(),
                    );
                });

                // Action buttons
                ui.horizontal(|ui| {
                    if !has_cookies_path
                        && tab_cache.default_cookies_exists
                        && dark_pill_button(ui, "Use detected file", None).clicked()
                    {
                        cfg.streaming.ytdlp_cookies_path =
                            Some(default_cookies_path.to_string_lossy().to_string());
                        tab_cache.cookies_checked_path = cfg.streaming.ytdlp_cookies_path.clone();
                        tab_cache.configured_cookies_exists = default_cookies_path.is_file();
                    }

                    if dark_pill_button(ui, "Browse", Some(Icon::Folder)).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Cookies file", &["txt"])
                            .pick_file()
                        {
                            let path_str = path.to_string_lossy().to_string();
                            tab_cache.configured_cookies_exists = path.is_file();
                            cfg.streaming.ytdlp_cookies_path = Some(path_str);
                            tab_cache.cookies_checked_path =
                                cfg.streaming.ytdlp_cookies_path.clone();
                        }
                    }

                    if ui
                        .add_enabled_ui(has_cookies_path, |ui| {
                            dark_pill_button(ui, "Clear", Some(Icon::Close))
                        })
                        .inner
                        .clicked()
                    {
                        cfg.streaming.ytdlp_cookies_path = None;
                        tab_cache.cookies_checked_path = None;
                        tab_cache.configured_cookies_exists = false;
                        tab_cache.default_cookies_exists = default_cookies_path.is_file();
                    }
                });
            });
        },
    );

    section_header(ui, "STORAGE & STREAM CACHE", theme);

    let cache_size = tab_cache.cache_size_bytes;
    let mut cleared_freed = None;

    setting_row_card(
        ui,
        theme,
        "Audio stream cache",
        "Temporary audio stream cache for instant zero-latency playback. Automatically pruned to 500 MB.",
        |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{:.1} MB / 500 MB limit",
                        cache_size as f64 / (1024.0 * 1024.0)
                    ))
                    .size(12.5)
                    .color(theme.text_secondary),
                );
                ui.add_space(8.0);

                if dark_pill_button(ui, "Clear Stream Cache", None).clicked() {
                    cleared_freed = Some(crate::streams::downloader::clear_stream_cache());
                    tab_cache.needs_refresh = true;
                }
            });
        },
    );

    if let Some(res) = cleared_freed {
        match res {
            Ok(freed) => {
                let freed_mb = freed as f64 / (1024.0 * 1024.0);
                cache_msg = Some(format!("Stream cache cleared ({freed_mb:.1} MB freed)"));
                tab_cache.cache_size_bytes = 0;
                ui.ctx().request_repaint();
            }
            Err(e) => {
                cache_msg = Some(format!("Failed to clear stream cache: {e}"));
            }
        }
    }

    if let Some(ref msg) = cache_msg {
        ui.add_space(2.0);
        ui.label(RichText::new(msg).size(11.0).color(theme.accent));
    }

    setting_row_card(
        ui,
        theme,
        "Remove stream songs",
        "Delete all streaming/imported tracks from the library so only local audio files remain.",
        |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{stream_tracks_count} stream tracks in library"))
                        .size(12.5)
                        .color(theme.text_secondary),
                );
                ui.add_space(8.0);

                if dark_pill_button(ui, "Delete All Stream Songs", Some(Icon::Trash)).clicked() {
                    if let Some(d) = db {
                        match d.delete_all_stream_tracks() {
                            Ok(deleted) => {
                                tab_cache.stream_tracks_count = 0;
                                delete_msg = Some(format!("Removed {deleted} stream tracks from library."));
                                if let Some(ref mut refresh) = on_refresh_library {
                                    **refresh = true;
                                }
                                ui.ctx().request_repaint();
                            }
                            Err(e) => {
                                delete_msg = Some(format!("Failed to delete stream tracks: {e}"));
                            }
                        }
                    }
                }
            });
        },
    );

    if let Some(ref msg) = delete_msg {
        ui.add_space(2.0);
        ui.label(RichText::new(msg).size(11.0).color(theme.accent));
    }

    ui.data_mut(|d| {
        d.insert_temp(cache_state_id, tab_cache);
        d.insert_temp(cache_msg_id, cache_msg);
        d.insert_temp(delete_msg_id, delete_msg);
    });
}

const SHORTCUT_CAPTURE_STATE_ID: &str = "eclipse_shortcut_capture_state";

#[derive(Clone, Default)]
struct ShortcutCaptureState {
    capturing: Option<ShortcutAction>,
    conflict: Option<ShortcutConflict>,
}

#[derive(Clone)]
struct ShortcutConflict {
    target: ShortcutAction,
    existing: ShortcutAction,
    binding: KeyBinding,
}

pub fn is_capturing_shortcut(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<ShortcutCaptureState>(egui::Id::new(SHORTCUT_CAPTURE_STATE_ID))
            .is_some_and(|s| s.capturing.is_some())
    })
}

pub fn clear_shortcut_capture_state(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<ShortcutCaptureState>(egui::Id::new(SHORTCUT_CAPTURE_STATE_ID));
    });
}

fn compact_action_chip(ui: &mut Ui, label: &str, theme: &Theme, emphasized: bool) -> egui::Response {
    let palette = theme.bento_palette();
    let font_id = theme.ui_font(11.5);
    let fg = if emphasized {
        contrast_text_for(palette.accent)
    } else {
        palette.text_secondary
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, fg);
    let desired = vec2(galley.size().x + 16.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if emphasized {
            if resp.hovered() {
                palette.accent_muted
            } else {
                palette.accent
            }
        } else if resp.hovered() {
            palette.bg_card_hover
        } else {
            palette.bg_sidebar
        };
        let border = if emphasized {
            palette.accent
        } else if resp.hovered() {
            palette.accent_soft
        } else {
            palette.seam
        };
        let rounding = if palette.frame_border_width > 0.0 {
            Rounding::same(palette.button_rounding)
        } else {
            Rounding::same(6.0)
        };
        ui.painter().rect_filled(rect, rounding, bg);
        ui.painter()
            .rect_stroke(rect, rounding, Stroke::new(1.0_f32, border));
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(text_pos, galley, fg);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn render_shortcuts_tab(ui: &mut Ui, cfg: &mut AppConfig, theme: &Theme) {
    let palette = theme.bento_palette();
    let state_id = egui::Id::new(SHORTCUT_CAPTURE_STATE_ID);
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<ShortcutCaptureState>(state_id))
        .unwrap_or_default();

    if let Some(target_action) = state.capturing {
        let key_events: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });

        for (key, modifiers) in key_events {
            if key == egui::Key::Escape {
                state.capturing = None;
                break;
            }
            if let Some(binding) = KeyBinding::from_event(key, modifiers) {
                if let Some(existing) = cfg.keybindings.find_conflict(target_action, &binding) {
                    state.conflict = Some(ShortcutConflict {
                        target: target_action,
                        existing,
                        binding,
                    });
                } else {
                    cfg.keybindings.set(target_action, Some(binding));
                    state.conflict = None;
                }
                state.capturing = None;
                break;
            }
        }
    }

    ui.horizontal(|ui| {
        section_header(ui, "GLOBAL KEYBOARD SHORTCUTS", theme);
        if cfg.keybindings.has_any_modified() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if compact_action_chip(ui, "Reset All Defaults", theme, false).clicked() {
                    cfg.keybindings.reset_all();
                    state.capturing = None;
                    state.conflict = None;
                }
            });
        }
    });

    if let Some(conflict) = state.conflict.clone() {
        let rounding = if palette.frame_border_width > 0.0 {
            Rounding::same(palette.card_rounding)
        } else {
            Rounding::same(8.0)
        };
        egui::Frame::none()
            .fill(palette.bg_card)
            .stroke(Stroke::new(1.0_f32, palette.accent))
            .rounding(rounding)
            .inner_margin(egui::Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} is already assigned to {}. Swap or reassign?",
                            conflict.binding.display_label(),
                            conflict.existing.label()
                        ))
                        .size(12.5)
                        .color(palette.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if compact_action_chip(ui, "Dismiss", theme, false).clicked() {
                            state.conflict = None;
                        }
                        if compact_action_chip(ui, "Reassign", theme, true).clicked() {
                            cfg.keybindings.set(conflict.existing, None);
                            cfg.keybindings
                                .set(conflict.target, Some(conflict.binding.clone()));
                            state.conflict = None;
                        }
                        if compact_action_chip(ui, "Swap", theme, false).clicked() {
                            let previous_target_binding = cfg.keybindings.get(conflict.target);
                            cfg.keybindings
                                .set(conflict.existing, previous_target_binding);
                            cfg.keybindings
                                .set(conflict.target, Some(conflict.binding.clone()));
                            state.conflict = None;
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    for action in ShortcutAction::ALL {
        let current_binding = cfg.keybindings.get(action);
        let is_capturing_row = state.capturing == Some(action);
        let is_modified = cfg.keybindings.is_modified(action);

        setting_row_card(ui, theme, action.label(), action.description(), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            if is_modified && compact_action_chip(ui, "Reset", theme, false).clicked() {
                cfg.keybindings.reset(action);
                if state.capturing == Some(action) {
                    state.capturing = None;
                }
                if state
                    .conflict
                    .as_ref()
                    .is_some_and(|c| c.target == action || c.existing == action)
                {
                    state.conflict = None;
                }
            }

            if current_binding.is_some()
                && compact_action_chip(ui, "Unbind", theme, false).clicked()
            {
                cfg.keybindings.set(action, None);
                if state.capturing == Some(action) {
                    state.capturing = None;
                }
                if state
                    .conflict
                    .as_ref()
                    .is_some_and(|c| c.target == action || c.existing == action)
                {
                    state.conflict = None;
                }
            }

            let pill_label = if is_capturing_row {
                "Press any key...".to_string()
            } else {
                current_binding
                    .as_ref()
                    .map(KeyBinding::display_label)
                    .unwrap_or_else(|| "Unbound".to_string())
            };
            let font_id = if is_capturing_row || current_binding.is_none() {
                theme.ui_font(11.5)
            } else {
                egui::FontId::monospace(11.5)
            };
            let fg = if is_capturing_row {
                contrast_text_for(palette.accent)
            } else if current_binding.is_some() {
                palette.text_primary
            } else {
                palette.text_muted
            };
            let galley = ui.painter().layout_no_wrap(pill_label, font_id, fg);
            let desired = vec2((galley.size().x + 20.0).max(76.0), 26.0);
            let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if is_capturing_row {
                    palette.accent
                } else if resp.hovered() {
                    palette.bg_card_hover
                } else {
                    palette.bg_sidebar
                };
                let border = if is_capturing_row || resp.hovered() {
                    palette.accent
                } else {
                    palette.seam
                };
                let rounding = if palette.frame_border_width > 0.0 {
                    Rounding::same(palette.button_rounding)
                } else {
                    Rounding::same(6.0)
                };
                ui.painter().rect_filled(rect, rounding, bg);
                ui.painter()
                    .rect_stroke(rect, rounding, Stroke::new(1.0_f32, border));
                let text_pos = egui::pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                );
                ui.painter().galley(text_pos, galley, fg);
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                ui.memory_mut(|m| m.surrender_focus(resp.id));
                if is_capturing_row {
                    state.capturing = None;
                } else {
                    state.capturing = Some(action);
                    state.conflict = None;
                }
            }
        });
    }

    ui.ctx().data_mut(|d| {
        if state.capturing.is_none() && state.conflict.is_none() {
            d.remove::<ShortcutCaptureState>(state_id);
        } else {
            d.insert_temp(state_id, state);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_tab_all_count_and_labels() {
        assert_eq!(SettingsTab::ALL.len(), 7);
        assert_eq!(SettingsTab::ALL[0].label(), "Appearance");
        assert_eq!(SettingsTab::ALL[1].label(), "Audio");
        assert_eq!(SettingsTab::ALL[2].label(), "Library");
        assert_eq!(SettingsTab::ALL[3].label(), "Lyrics");
        assert_eq!(SettingsTab::ALL[4].label(), "Streaming");
        assert_eq!(SettingsTab::ALL[5].label(), "Shortcuts");
        assert_eq!(SettingsTab::ALL[6].label(), "Plugins");
    }

    #[test]
    fn test_appearance_tab_shows_community_theme_plugins_and_plugins_tab() {
        let dir = tempfile::TempDir::new().unwrap();
        let pdir = dir.path().join("midnight");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(
            pdir.join("plugin.toml"),
            "id = \"com.test.midnight\"\nname = \"Midnight\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"theme\"\nentry = \"theme.toml\"\n",
        )
        .unwrap();
        std::fs::write(pdir.join("theme.toml"), "accent = \"#77CCFF\"\n").unwrap();

        let mut mgr = crate::plugins::PluginManager::new(dir.path().to_path_buf(), &[]);
        let ctx = egui::Context::default();
        let tab_id = egui::Id::new("eclipse_settings_active_tab");
        let theme = Theme::eclipse_dark(None);

        for tab in [SettingsTab::Appearance, SettingsTab::Plugins] {
            let _ = ctx.run(Default::default(), |ctx| {
                ctx.data_mut(|d| d.insert_temp(tab_id, tab));
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut cfg = AppConfig::default();
                    cfg.set_theme_plugin("com.test.midnight");
                    let mut on_rescan = false;
                    let mut on_add_folder = false;
                    let mut on_theme_changed = false;
                    let mut on_reload_themes = false;
                    let mut on_reload_plugins = false;
                    render_settings(
                        ui,
                        &mut cfg,
                        &theme,
                        &mut on_rescan,
                        &mut on_add_folder,
                        &mut on_theme_changed,
                        None,
                        None,
                        None,
                        &[],
                        &mut on_reload_themes,
                        None,
                        Some(&mut mgr),
                        Some(&mut on_reload_plugins),
                    );
                });
            });
        }
    }

    #[test]
    fn test_pill_toggle_switch_logic() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let mut val = false;
                let _resp = pill_toggle_switch(ui, &mut val, &theme);
                assert!(!val);
            });
        });
    }

    #[test]
    fn test_segmented_pill_group_selection() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let options = [
                    ("off", "Off"),
                    ("rg_track", "RG Track"),
                    ("rg_album", "RG Album"),
                ];
                let mut current = "off".to_string();
                let _changed = segmented_pill_group(ui, &options, &mut current, &theme);
                assert_eq!(current, "off");
            });
        });
    }

    #[test]
    fn test_render_settings_smoke_render() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut cfg = AppConfig::default();
                let theme = Theme::from_name("Eclipse", None);
                let mut on_rescan = false;
                let mut on_add_folder = false;
                let mut on_theme_changed = false;
                let mut on_reload_themes = false;

                render_settings(
                    ui,
                    &mut cfg,
                    &theme,
                    &mut on_rescan,
                    &mut on_add_folder,
                    &mut on_theme_changed,
                    None,
                    None,
                    None,
                    &[],
                    &mut on_reload_themes,
                    None,
                    None,
                    None,
                );
            });
        });
    }

    #[test]
    fn test_render_all_individual_tabs() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let tab_id = egui::Id::new("eclipse_settings_active_tab");

                for tab in SettingsTab::ALL {
                    ui.ctx().data_mut(|d| d.insert_temp(tab_id, tab));
                    let mut cfg = AppConfig::default();
                    let mut on_rescan = false;
                    let mut on_add_folder = false;
                    let mut on_theme_changed = false;
                    let mut on_reload_themes = false;

                    render_settings(
                        ui,
                        &mut cfg,
                        &theme,
                        &mut on_rescan,
                        &mut on_add_folder,
                        &mut on_theme_changed,
                        None,
                        None,
                        None,
                        &[],
                        &mut on_reload_themes,
                        None,
                        None,
                        None,
                    );
                }
            });
        });
    }

    #[test]
    fn test_render_micro_label_and_section_headers() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                render_micro_label(ui, "PREFERENCES", theme.text_muted);
                section_header(ui, "OUTPUT", &theme);
                section_header(ui, "TRANSITIONS", &theme);
                section_header(ui, "LOUDNESS", &theme);
            });
        });
    }

    #[test]
    fn test_shortcuts_list_valid() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let mut cfg = AppConfig::default();
                render_shortcuts_tab(ui, &mut cfg, &theme);
            });
        });
    }

    #[test]
    fn test_render_streaming_tab_with_stream_cache_section() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut cfg = AppConfig::default();
                let theme = Theme::from_name("Eclipse", None);
                render_streaming_tab(ui, &mut cfg, &theme, None, None);
            });
        });
    }

    #[test]
    fn test_render_streaming_tab_delete_stream_songs_flow() {
        let db = crate::library::db::Database::open_in_memory().expect("open memory db");
        let stream_track = crate::library::model::Track {
            id: 0,
            path: "stream:spotify:flow_test_1".to_string(),
            title: "Test Stream".to_string(),
            artist: "Streamer".to_string(),
            album_artist: "Streamer".to_string(),
            album: "Single".to_string(),
            genre: "Electronic".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 320,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };
        db.upsert_track(&stream_track).expect("insert stream track");
        assert_eq!(db.get_stream_tracks_count().unwrap(), 1);

        let ctx = egui::Context::default();
        let mut refreshed = false;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut cfg = AppConfig::default();
                let theme = Theme::from_name("Eclipse", None);
                render_streaming_tab(ui, &mut cfg, &theme, Some(&db), Some(&mut refreshed));
            });
        });
    }

    #[test]
    fn test_setting_row_card_and_segmented_pill_group_styling() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let theme = Theme::from_name("Eclipse", None);
                let palette = theme.bento_palette();

                let val = setting_row_card(ui, &theme, "Title", "Subtitle", |_ui| 42);
                assert_eq!(val, 42);

                let options = [("a", "Alpha"), ("b", "Beta")];
                let mut current = "a".to_string();
                let changed = segmented_pill_group(ui, &options, &mut current, &theme);
                assert!(!changed);
                assert_eq!(current, "a");
                assert_eq!(palette.bg_card, Color32::from_rgb(37, 42, 52));
            });
        });
    }

    #[test]
    fn test_kbd_badge_preserves_modifier_order_in_rtl_parent() {
        let ctx = egui::Context::default();
        let theme = Theme::crimson_terminal();
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    kbd_badge(ui, "Ctrl + Right", &theme);
                });
            });
        });
        let find_x = |needle: &str| -> Option<f32> {
            fn walk(shape: &egui::epaint::Shape, needle: &str) -> Option<f32> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text() == needle => Some(t.pos.x),
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|cs| walk(&cs.shape, needle))
        };
        let x_ctrl = find_x("Ctrl").expect("Ctrl badge rendered");
        let x_right = find_x("Right").expect("Right badge rendered");
        assert!(x_ctrl < x_right, "Expected Ctrl ({x_ctrl}) left of Right ({x_right})");
    }
}
