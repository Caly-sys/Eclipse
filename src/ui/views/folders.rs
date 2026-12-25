use crate::audio::PlayerController;
use crate::library::model::Track;
use crate::ui::icons::{icon_button, paint_icon, render_icon, Icon};
use crate::ui::theme::Theme;
use egui::{vec2, FontId, Layout, Rect, RichText, Rounding, ScrollArea, Stroke, Ui};
use std::path::Path;

#[derive(Default)]
pub struct FoldersViewState {
    pub selected_folder: Option<String>,
}

fn folder_common_format(tracks: &[&Track]) -> Option<String> {
    let first = tracks.first()?.format.trim();
    if first.is_empty() {
        return None;
    }
    if tracks
        .iter()
        .all(|t| t.format.trim().eq_ignore_ascii_case(first))
    {
        Some(first.to_ascii_uppercase())
    } else {
        None
    }
}

fn render_add_folder_button(ui: &mut Ui, theme: &Theme, on_add_folder: &mut bool) {
    let (btn_rect, btn_resp) = ui.allocate_exact_size(vec2(106.0, 28.0), egui::Sense::click());
    let btn_bg = if btn_resp.hovered() {
        theme.surface_hover
    } else {
        theme.card
    };
    let btn_stroke = if btn_resp.hovered() {
        Stroke::new(1.0_f32, theme.border_accent)
    } else {
        Stroke::new(1.0_f32, theme.border)
    };
    ui.painter()
        .rect_filled(btn_rect, Rounding::same(6.0), btn_bg);
    ui.painter()
        .rect_stroke(btn_rect, Rounding::same(6.0), btn_stroke);

    let icon_r = Rect::from_center_size(
        egui::pos2(btn_rect.min.x + 16.0, btn_rect.center().y),
        vec2(12.0, 12.0),
    );
    paint_icon(ui.painter(), Icon::Plus, icon_r, theme.accent);

    ui.painter().text(
        egui::pos2(btn_rect.min.x + 28.0, btn_rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Add Folder",
        FontId::proportional(12.0),
        theme.accent,
    );

    if btn_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if btn_resp.clicked() {
        *on_add_folder = true;
    }
}

pub fn render_folders(
    ui: &mut Ui,
    folders: &[String],
    tracks: &[Track],
    state: &mut FoldersViewState,
    player: &mut PlayerController,
    theme: &Theme,
    on_add_folder: &mut bool,
) {
    let ascii_pal = (crate::ui::ascii::active_style(ui.ctx()) == crate::config::AsciiStyle::Subtle)
        .then(|| crate::ui::ascii::AsciiPalette::from_theme(theme));

    ui.vertical(|ui| {
        if let Some(ref ap) = ascii_pal {
            let stat = format!("{} FOLDERS", folders.len());
            crate::ui::ascii::paint_tab_header(
                ui,
                "LIBRARY",
                7,
                "Folders",
                Some(&stat),
                ap,
                theme.text_primary,
                |ui| {
                    render_add_folder_button(ui, theme, on_add_folder);
                },
            );

            // Monospace navigable breadcrumb (`ROOT / SEG1 / SEG2`) scrolling horizontally if deep
            ScrollArea::horizontal()
                .id_salt("folders_ascii_breadcrumb")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        let root_color = if state.selected_folder.is_none() {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        };
                        let root_resp = ui.add(
                            egui::Label::new(
                                RichText::new("ROOT")
                                    .font(FontId::monospace(11.0))
                                    .color(root_color)
                                    .strong(),
                            )
                            .sense(egui::Sense::click()),
                        );
                        if root_resp.hovered() && state.selected_folder.is_some() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if root_resp.clicked() {
                            state.selected_folder = None;
                        }

                        if let Some(ref active_folder) = state.selected_folder {
                            let segments: Vec<String> = Path::new(active_folder)
                                .components()
                                .filter_map(|c| {
                                    let s = c.as_os_str().to_string_lossy();
                                    let trimmed = s.trim_matches(['\\', '/']);
                                    if trimmed.is_empty() {
                                        None
                                    } else {
                                        Some(trimmed.to_ascii_uppercase())
                                    }
                                })
                                .collect();
                            for (idx, seg) in segments.iter().enumerate() {
                                ui.label(
                                    RichText::new(" / ")
                                        .font(FontId::monospace(11.0))
                                        .color(ap.index_prefix),
                                );
                                let is_last = idx + 1 == segments.len();
                                ui.label(
                                    RichText::new(seg)
                                        .font(FontId::monospace(11.0))
                                        .color(if is_last {
                                            theme.text_primary
                                        } else {
                                            theme.text_secondary
                                        }),
                                );
                            }
                        }
                    });
                });
            ui.add_space(6.0);
        } else {
            ui.horizontal(|ui| {
                render_icon(ui, Icon::Folder, 18.0, theme.accent);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Music Folders")
                        .size(18.0)
                        .color(theme.text_primary)
                        .strong(),
                );

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    render_add_folder_button(ui, theme, on_add_folder);
                });
            });

            ui.add_space(8.0);
        }

        if folders.is_empty() {
            if let Some(ref ap) = ascii_pal {
                ui.vertical_centered(|ui| {
                    ui.add_space(48.0);
                    crate::ui::ascii::paint_ascii_empty_state(ui, ap, "NO FOLDERS");
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Click Add Folder to watch a local music directory.")
                            .size(12.0)
                            .color(theme.text_muted),
                    );
                });
                return;
            }
        }

        ScrollArea::vertical()
            .id_salt("folders_view_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

                for folder in folders {
                    let folder_path = Path::new(folder);
                    let folder_name = folder_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(folder);

                    let folder_tracks: Vec<&Track> = tracks
                        .iter()
                        .filter(|t| t.path.starts_with(folder))
                        .collect();

                    let is_expanded = state.selected_folder.as_deref() == Some(folder);

                    let mut frame = if is_expanded {
                        let mut f = theme.glass_frame(10.0);
                        f.stroke = Stroke::new(1.0_f32, theme.border_accent);
                        f
                    } else {
                        theme.card_frame(10.0)
                    };
                    frame.inner_margin = egui::Margin::same(12.0);

                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            render_icon(ui, Icon::Folder, 20.0, theme.accent);
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(folder_name)
                                        .size(14.0)
                                        .color(theme.text_primary)
                                        .strong(),
                                );
                                let path_text = if ascii_pal.is_some() {
                                    RichText::new(folder)
                                        .font(FontId::monospace(10.5))
                                        .color(theme.text_muted)
                                } else {
                                    RichText::new(folder).size(11.0).color(theme.text_muted)
                                };
                                ui.label(path_text);
                            });

                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                let arrow_icon = if is_expanded {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                };
                                if icon_button(ui, arrow_icon, 14.0, theme.text_secondary).clicked()
                                {
                                    if is_expanded {
                                        state.selected_folder = None;
                                    } else {
                                        state.selected_folder = Some(folder.clone());
                                    }
                                }

                                if let Some(ref ap) = ascii_pal {
                                    let count_tag = match folder_common_format(&folder_tracks) {
                                        Some(fmt) => format!("[{} {}]", folder_tracks.len(), fmt),
                                        None => format!("[{}]", folder_tracks.len()),
                                    };
                                    ui.label(
                                        RichText::new(count_tag)
                                            .font(FontId::monospace(11.5))
                                            .color(ap.index_prefix),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(format!("{} Tracks", folder_tracks.len()))
                                            .size(12.0)
                                            .color(theme.text_muted),
                                    );
                                }
                            });
                        });

                        // Show tracks if expanded
                        if is_expanded {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(8.0);

                            if folder_tracks.is_empty() {
                                if let Some(ref ap) = ascii_pal {
                                    crate::ui::ascii::paint_ascii_empty_state(
                                        ui,
                                        ap,
                                        "EMPTY FOLDER",
                                    );
                                }
                            } else {
                                let total = folder_tracks.len();
                                for (i, t) in folder_tracks.iter().enumerate() {
                                    let is_last = i + 1 == total;
                                    let row_resp = ui.horizontal(|ui| {
                                        if ascii_pal.is_some() {
                                            ui.add_space(18.0);
                                        }
                                        if let Some(ref ap) = ascii_pal {
                                            let idx_str =
                                                crate::ui::ascii::format_track_index(i + 1, total);
                                            ui.label(
                                                RichText::new(idx_str)
                                                    .font(FontId::monospace(10.5))
                                                    .color(ap.index_prefix),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(format!("{}", i + 1))
                                                    .size(11.0)
                                                    .color(theme.text_muted),
                                            );
                                        }
                                        ui.add_space(6.0);
                                        let btn = ui.add(
                                            egui::Button::new(
                                                RichText::new(t.display_title())
                                                    .size(12.5)
                                                    .color(theme.text_primary),
                                            )
                                            .fill(egui::Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        );

                                        if btn.clicked() {
                                            let list: Vec<Track> =
                                                folder_tracks.iter().map(|&tr| tr.clone()).collect();
                                            player.load_queue(list, i);
                                        }

                                        ui.with_layout(
                                            Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let dur_txt = if ascii_pal.is_some() {
                                                    RichText::new(t.formatted_duration())
                                                        .font(FontId::monospace(11.0))
                                                        .color(theme.text_muted)
                                                } else {
                                                    RichText::new(t.formatted_duration())
                                                        .size(11.5)
                                                        .color(theme.text_muted)
                                                };
                                                ui.label(dur_txt);
                                            },
                                        );
                                    });
                                    if let Some(ref ap) = ascii_pal {
                                        crate::ui::ascii::paint_tree_guides(
                                            ui.painter(),
                                            row_resp.response.rect,
                                            1,
                                            18.0,
                                            is_last,
                                            &[],
                                            ap,
                                        );
                                    }
                                }
                            }
                        }
                    });
                }
            });
    });
}
