use crate::config::AppConfig;
use crate::library::db::Database;
use crate::plugins::{PluginKind, PluginManager, PluginSettingType, PluginStatus};
use crate::ui::components::dark_pill_button;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::{contrast_text_for, Theme};
use crate::ui::views::settings::{pill_toggle_switch, section_header};
use egui::{vec2, Color32, Frame, Layout, Margin, RichText, Rounding, Stroke, Ui};
use std::collections::HashMap;

fn persist_plugin_settings(
    db: Option<&Database>,
    plugin_manager: &mut PluginManager,
    plugin_id: &str,
    draft: &HashMap<String, String>,
) -> String {
    let entries: Vec<(String, String)> = draft
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(database) = db {
        match database.set_plugin_settings(plugin_id, &entries) {
            Ok(()) => {
                plugin_manager.update_plugin_settings(plugin_id, draft.clone());
                "Saved".to_string()
            }
            Err(e) => format!("Save failed: {e}"),
        }
    } else {
        plugin_manager.update_plugin_settings(plugin_id, draft.clone());
        "Saved".to_string()
    }
}

/// Renders the `Settings -> Plugins` tab using Eclipse's dark palette and vector icons.
#[allow(clippy::too_many_arguments)]
pub fn render_plugins_tab(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    theme: &Theme,
    db: Option<&Database>,
    plugin_manager: &mut PluginManager,
    on_theme_changed: &mut bool,
    on_reload_plugins: &mut bool,
) {
    let palette = theme.bento_palette();
    section_header(ui, "PLUGINS", theme);

    let card_stroke = if palette.frame_border_width > 0.0 {
        Stroke::new(palette.frame_border_width, palette.seam)
    } else {
        Stroke::NONE
    };

    let total = plugin_manager.plugins().len();
    let loaded_count = plugin_manager
        .plugins()
        .iter()
        .filter(|p| p.status == PluginStatus::Loaded)
        .count();
    let error_count = plugin_manager
        .plugins()
        .iter()
        .filter(|p| matches!(p.status, PluginStatus::Error(_)))
        .count();

    let count_summary = if total == 0 {
        "0 installed plugins".to_string()
    } else if error_count > 0 {
        format!("{total} installed ({loaded_count} active, {error_count} error)")
    } else {
        format!("{total} installed ({loaded_count} active)")
    };

    // 1. Header bar card: plugin count, Reload, Open Folder
    Frame::none()
        .fill(palette.bg_card)
        .stroke(card_stroke)
        .rounding(Rounding::same(palette.card_rounding))
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Installed Plugins")
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(&count_summary)
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                });

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    let reload_label = if plugin_manager.is_reloading() {
                        "Reloading..."
                    } else {
                        "Reload"
                    };
                    if dark_pill_button(ui, reload_label, Some(Icon::Refresh)).clicked()
                        && !plugin_manager.is_reloading()
                    {
                        *on_reload_plugins = true;
                    }
                    if dark_pill_button(ui, "Open Folder", Some(Icon::Folder)).clicked() {
                        crate::ui::file_ops::reveal_in_file_explorer(plugin_manager.plugins_dir());
                    }
                });
            });
        });

    ui.add_space(10.0);

    // 2. Empty state when no plugins are installed
    let snapshot: Vec<_> = plugin_manager.plugins().to_vec();
    if snapshot.is_empty() {
        Frame::none()
            .fill(palette.bg_card)
            .stroke(card_stroke)
            .rounding(Rounding::same(palette.card_rounding))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon_rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                    paint_icon(ui.painter(), Icon::Palette, icon_rect, palette.accent);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("No plugins found yet")
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Place each plugin in a subfolder under {} with a plugin.toml manifest and entry file:",
                        plugin_manager.plugins_dir().display()
                    ))
                    .size(12.0)
                    .color(palette.text_secondary),
                );
                ui.add_space(8.0);
                Frame::none()
                    .fill(palette.bg_bar)
                    .stroke(Stroke::new(1.0_f32, palette.seam))
                    .rounding(Rounding::same(palette.button_rounding.min(6.0)))
                    .inner_margin(Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "plugins/my-plugin/plugin.toml\n\
                                 id = \"dev.example.my-plugin\"\n\
                                 name = \"My Plugin\"\n\
                                 version = \"1.0.0\"\n\
                                 api_version = \"1\"\n\
                                 kind = \"theme\" # or \"lua\" / \"visualizer\"\n\
                                 entry = \"theme.toml\"",
                            )
                            .font(egui::FontId::monospace(11.5))
                            .color(palette.text_secondary),
                        );
                    });
            });
        return;
    }

    // 3. Plugin cards
    for plugin in &snapshot {
        let is_active_theme = plugin.kind == PluginKind::Theme
            && cfg
                .plugins
                .active_theme_plugin_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&plugin.id));
        let is_active_visualizer = plugin.kind == PluginKind::Visualizer
            && cfg
                .plugins
                .active_visualizer_plugin_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&plugin.id));
        let is_active_dsp = plugin.kind == PluginKind::Dsp && cfg.is_dsp_plugin_active(&plugin.id);
        let needs_native_trust = plugin.kind == PluginKind::Dsp
            && plugin.is_native_dsp
            && plugin
                .binary_sha256
                .as_deref()
                .is_none_or(|h| !cfg.is_native_plugin_trusted(&plugin.id, h));

        Frame::none()
            .fill(palette.bg_card)
            .stroke(if is_active_theme || is_active_visualizer || is_active_dsp {
                Stroke::new(1.5_f32, palette.accent)
            } else {
                card_stroke
            })
            .rounding(Rounding::same(palette.card_rounding))
            .inner_margin(Margin::same(14.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    ui.label(
                        RichText::new(&plugin.name)
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(format!("v{}", plugin.version))
                            .font(egui::FontId::monospace(11.0))
                            .color(palette.text_muted),
                    );

                    // Kind pill (e.g. THEME)
                    let pill_bg = palette.accent_muted;
                    let pill_fg = contrast_text_for(pill_bg);
                    Frame::none()
                        .fill(pill_bg)
                        .rounding(Rounding::same(palette.button_rounding.min(4.0)))
                        .inner_margin(Margin::symmetric(6.0, 2.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(plugin.kind.label())
                                    .font(egui::FontId::monospace(10.0))
                                    .strong()
                                    .color(pill_fg),
                            );
                        });

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                        let mut enabled = plugin.enabled;
                        ui.add_enabled_ui(!needs_native_trust, |ui| {
                            if pill_toggle_switch(ui, &mut enabled, theme).changed() {
                                cfg.set_plugin_enabled(&plugin.id, enabled);
                                plugin_manager.set_plugin_enabled(&plugin.id, enabled);
                                if plugin.kind == PluginKind::Dsp {
                                    plugin_manager.sync_dsp_chain(cfg);
                                    plugin_manager.sync_active_dsp_watchers(
                                        cfg,
                                        Some(ui.ctx().clone()),
                                    );
                                }
                                *on_theme_changed = true;
                            }
                        });

                        if needs_native_trust {
                            if let Some(ref sha256) = plugin.binary_sha256 {
                                if dark_pill_button(ui, "Trust & Enable", Some(Icon::Check))
                                    .clicked()
                                {
                                    cfg.trust_native_plugin(&plugin.id, sha256.clone());
                                    cfg.set_plugin_enabled(&plugin.id, true);
                                    plugin_manager.set_plugin_enabled(&plugin.id, true);
                                    cfg.set_dsp_plugin_active(&plugin.id, true);
                                    plugin_manager.sync_dsp_chain(cfg);
                                    *on_theme_changed = true;
                                }
                            }
                        } else if plugin.enabled
                            && plugin.kind == PluginKind::Dsp
                            && plugin.status == PluginStatus::Loaded
                        {
                            let dsp_btn_label = if is_active_dsp { "Bypass" } else { "Active" };
                            if dark_pill_button(ui, dsp_btn_label, Some(Icon::Sliders)).clicked() {
                                cfg.set_dsp_plugin_active(&plugin.id, !is_active_dsp);
                                plugin_manager.sync_dsp_chain(cfg);
                                plugin_manager.sync_active_dsp_watchers(
                                    cfg,
                                    Some(ui.ctx().clone()),
                                );
                                *on_theme_changed = true;
                            }
                        }

                        if plugin.enabled
                            && matches!(plugin.kind, PluginKind::Theme | PluginKind::Visualizer)
                            && plugin.status == PluginStatus::Loaded
                        {
                            let is_active = is_active_theme || is_active_visualizer;
                            if is_active {
                                Frame::none()
                                    .fill(palette.accent)
                                    .rounding(Rounding::same(999.0))
                                    .inner_margin(Margin::symmetric(10.0, 5.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                                            let fg = contrast_text_for(palette.accent);
                                            let (ic_r, _) = ui.allocate_exact_size(
                                                vec2(12.0, 12.0),
                                                egui::Sense::hover(),
                                            );
                                            paint_icon(ui.painter(), Icon::Check, ic_r, fg);
                                            ui.label(
                                                RichText::new("Active")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(fg),
                                            );
                                        });
                                    });
                            } else {
                                let icon = if plugin.kind == PluginKind::Visualizer {
                                    Icon::BarChart
                                } else {
                                    Icon::Palette
                                };
                                if dark_pill_button(ui, "Apply", Some(icon)).clicked() {
                                    if plugin.kind == PluginKind::Theme {
                                        cfg.set_theme_plugin(plugin.id.clone());
                                    } else {
                                        cfg.set_visualizer_plugin(Some(plugin.id.clone()));
                                        plugin_manager.sync_active_visualizer_watcher(
                                            Some(&plugin.id),
                                            Some(ui.ctx().clone()),
                                        );
                                    }
                                    *on_theme_changed = true;
                                }
                            }
                        }

                        if !plugin.setting_schemas.is_empty() {
                            let open_id = egui::Id::new(("plugin_cfg_open", &plugin.id));
                            let is_open = ui.ctx().data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                            let btn_label = if is_open { "Close" } else { "Configure" };
                            if dark_pill_button(ui, btn_label, Some(Icon::Sliders)).clicked() {
                                ui.ctx().data_mut(|d| d.insert_temp(open_id, !is_open));
                            }
                        }

                        let log_entries = plugin.logs.snapshot();
                        if !log_entries.is_empty() {
                            let logs_id = egui::Id::new(("plugin_logs_open", &plugin.id));
                            let logs_open = ui.ctx().data(|d| d.get_temp::<bool>(logs_id)).unwrap_or(false);
                            let lbl = if logs_open { "Hide Logs" } else { "Logs" };
                            if dark_pill_button(ui, lbl, Some(Icon::Info)).clicked() {
                                ui.ctx().data_mut(|d| d.insert_temp(logs_id, !logs_open));
                            }
                        }
                    });
                });

                let mut meta_parts = Vec::new();
                if let Some(ref author) = plugin.author {
                    meta_parts.push(format!("by {author}"));
                }
                if let Some(ref desc) = plugin.description {
                    meta_parts.push(desc.clone());
                }
                if !meta_parts.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(meta_parts.join(" - "))
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                }

                if needs_native_trust {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (ic_r, _) =
                            ui.allocate_exact_size(vec2(13.0, 13.0), egui::Sense::hover());
                        let warn_col = Color32::from_rgb(230, 186, 112);
                        paint_icon(ui.painter(), Icon::Info, ic_r, warn_col);
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Native code runs unsandboxed - only trust binaries you built or verified")
                                .size(11.5)
                                .color(warn_col),
                        );
                    });
                }

                if let Some(err_msg) = plugin.status.error_message() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (ic_r, _) =
                            ui.allocate_exact_size(vec2(13.0, 13.0), egui::Sense::hover());
                        let err_col = Color32::from_rgb(228, 134, 134);
                        paint_icon(ui.painter(), Icon::Info, ic_r, err_col);
                        ui.add_space(4.0);
                        ui.label(RichText::new(err_msg).size(11.5).color(err_col));
                    });
                }

                // Collapsible Configure drawer for [settings.<key>]
                let open_id = egui::Id::new(("plugin_cfg_open", &plugin.id));
                let cfg_open = !plugin.setting_schemas.is_empty()
                    && ui.ctx().data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                if cfg_open {
                    ui.add_space(8.0);
                    let draft_id = egui::Id::new(("plugin_cfg_draft", &plugin.id));
                    let saved_note_id = egui::Id::new(("plugin_cfg_saved", &plugin.id));
                    let mut draft: HashMap<String, String> = ui.ctx().data_mut(|d| {
                        d.get_temp_mut_or_insert_with(draft_id, || plugin.config_values.clone())
                            .clone()
                    });

                    Frame::none()
                        .fill(palette.bg_bar)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(palette.button_rounding.min(6.0)))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            for schema in &plugin.setting_schemas {
                                let mut val = draft
                                    .get(&schema.key)
                                    .cloned()
                                    .unwrap_or_else(|| {
                                        schema.default.clone().unwrap_or_default()
                                    });
                                let mut save_after_drag = false;
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.set_min_width(150.0);
                                        ui.label(
                                            RichText::new(&schema.label)
                                                .size(12.0)
                                                .strong()
                                                .color(palette.text_primary),
                                        );
                                        if let Some(ref desc) = schema.description {
                                            ui.label(
                                                RichText::new(desc)
                                                    .size(11.0)
                                                    .color(palette.text_muted),
                                            );
                                        }
                                    });
                                    ui.with_layout(
                                        Layout::right_to_left(egui::Align::Center),
                                        |ui| match schema.value_type {
                                            PluginSettingType::Bool => {
                                                let mut b = val.eq_ignore_ascii_case("true")
                                                    || val == "1";
                                                if pill_toggle_switch(ui, &mut b, theme).changed() {
                                                    val = b.to_string();
                                                }
                                            }
                                            PluginSettingType::Secret => {
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut val)
                                                        .password(true)
                                                        .desired_width(240.0)
                                                        .text_color(palette.text_primary),
                                                );
                                            }
                                            PluginSettingType::String => {
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut val)
                                                        .desired_width(240.0)
                                                        .text_color(palette.text_primary),
                                                );
                                            }
                                            PluginSettingType::Number => {
                                                if let (Some(min), Some(max)) =
                                                    (schema.min, schema.max)
                                                {
                                                    let mut num = val
                                                        .trim()
                                                        .parse::<f64>()
                                                        .ok()
                                                        .filter(|v| v.is_finite())
                                                        .unwrap_or(min)
                                                        .clamp(min, max);
                                                    let val_text = format!("{num:.2}");
                                                    ui.label(
                                                        RichText::new(val_text)
                                                            .font(egui::FontId::monospace(11.5))
                                                            .color(palette.text_primary),
                                                    );
                                                    let mut slider =
                                                        egui::Slider::new(&mut num, min..=max)
                                                            .show_value(false);
                                                    if let Some(step) = schema.step {
                                                        slider = slider.step_by(step);
                                                    }
                                                    let resp = ui.add(slider);
                                                    if resp.changed() {
                                                        val = format!("{num:.4}");
                                                        if plugin.kind == PluginKind::Dsp {
                                                            plugin_manager.set_dsp_param_live(
                                                                &plugin.id,
                                                                &schema.key,
                                                                num as f32,
                                                            );
                                                        }
                                                    }
                                                    if resp.drag_stopped() {
                                                        save_after_drag = true;
                                                    }
                                                } else {
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut val)
                                                            .desired_width(240.0)
                                                            .text_color(palette.text_primary),
                                                    );
                                                }
                                            }
                                        },
                                    );
                                });
                                draft.insert(schema.key.clone(), val);
                                if save_after_drag {
                                    let msg = persist_plugin_settings(
                                        db,
                                        plugin_manager,
                                        &plugin.id,
                                        &draft,
                                    );
                                    ui.ctx()
                                        .data_mut(|d| d.insert_temp(saved_note_id, msg));
                                }
                            }

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if dark_pill_button(ui, "Save", Some(Icon::Check)).clicked() {
                                    let status_msg = persist_plugin_settings(
                                        db,
                                        plugin_manager,
                                        &plugin.id,
                                        &draft,
                                    );
                                    ui.ctx()
                                        .data_mut(|d| d.insert_temp(saved_note_id, status_msg));
                                }

                                if let Some(note) =
                                    ui.ctx().data(|d| d.get_temp::<String>(saved_note_id))
                                {
                                    ui.label(
                                        RichText::new(note)
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                    );
                                }
                            });
                        });

                    ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft));
                }

                // Collapsible bounded Logs viewer
                let logs_id = egui::Id::new(("plugin_logs_open", &plugin.id));
                let logs_open =
                    ui.ctx().data(|d| d.get_temp::<bool>(logs_id)).unwrap_or(false);
                let log_entries = plugin.logs.snapshot();
                if logs_open && !log_entries.is_empty() {
                    ui.add_space(6.0);
                    Frame::none()
                        .fill(palette.bg_bar)
                        .stroke(Stroke::new(1.0_f32, palette.seam))
                        .rounding(Rounding::same(palette.button_rounding.min(6.0)))
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                            for entry in log_entries.iter().rev().take(12).rev() {
                                let col = if entry.level == "ERROR" {
                                    Color32::from_rgb(228, 134, 134)
                                } else {
                                    palette.text_secondary
                                };
                                ui.label(
                                    RichText::new(format!("[{}] {}", entry.level, entry.message))
                                        .font(egui::FontId::monospace(11.0))
                                        .color(col),
                                );
                            }
                        });
                }
            });

        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_render_plugins_tab_empty_loaded_and_error_states() {
        let dir = TempDir::new().unwrap();
        let mut cfg = AppConfig::default();
        let theme = Theme::eclipse_dark(None);
        let ctx = egui::Context::default();

        // 1. Empty state
        let mut empty_mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut tc = false;
                let mut rp = false;
                render_plugins_tab(
                    ui,
                    &mut cfg,
                    &theme,
                    None,
                    &mut empty_mgr,
                    &mut tc,
                    &mut rp,
                );
            });
        });

        // 2. Loaded theme + Lua plugin with settings & error state
        let good = dir.path().join("good");
        fs::create_dir_all(&good).unwrap();
        fs::write(
            good.join("plugin.toml"),
            "id = \"com.test.good\"\nname = \"Good Theme\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"theme\"\nentry = \"theme.toml\"\nauthor = \"Author\"\ndescription = \"Desc\"\n",
        )
        .unwrap();
        fs::write(good.join("theme.toml"), "accent = \"#AA66FF\"\n").unwrap();

        let lua_dir = dir.path().join("lua");
        fs::create_dir_all(&lua_dir).unwrap();
        fs::write(
            lua_dir.join("plugin.toml"),
            "id = \"com.test.lua\"\nname = \"Lua Plugin\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"lua\"\nentry = \"main.lua\"\ncapabilities = [\"scrobble\"]\n\n[settings.api_key]\nlabel = \"API Key\"\ntype = \"secret\"\n",
        )
        .unwrap();
        fs::write(lua_dir.join("main.lua"), "function on_scrobble(t) end\n").unwrap();

        let bad = dir.path().join("bad");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("plugin.toml"), "broken = [toml").unwrap();

        let mut mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        cfg.set_theme_plugin("com.test.good");
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(("plugin_cfg_open", "com.test.lua")), true);
        });
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut tc = false;
                let mut rp = false;
                render_plugins_tab(ui, &mut cfg, &theme, None, &mut mgr, &mut tc, &mut rp);
            });
        });
    }
}
