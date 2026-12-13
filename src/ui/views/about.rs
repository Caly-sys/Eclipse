use crate::ui::changelog::{embedded_changelog, ChangelogCategory, ChangelogRelease};
use crate::ui::components::pill_badge;
use crate::ui::icons::{paint_icon, Icon};
use crate::ui::theme::{contrast_text_for, readable_accent_fg, Theme};
use crate::ui::views::settings::segmented_pill_group;
use egui::{pos2, vec2, Color32, CursorIcon, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum AboutTab {
    #[default]
    Overview,
    Changelog,
}

#[derive(Clone, Default)]
struct AboutViewState {
    tab: AboutTab,
    expanded_versions: HashSet<String>,
    initialized_defaults: bool,
}

impl AboutViewState {
    fn ensure_defaults(&mut self, releases: &[ChangelogRelease]) {
        if !self.initialized_defaults {
            self.initialized_defaults = true;
            if let Some(latest) = releases.first() {
                self.expanded_versions.insert(latest.version.clone());
            }
        }
    }
}

pub fn render_about(ui: &mut Ui, theme: &Theme) {
    let state_id = Id::new("eclipse_about_view_state");
    let mut state: AboutViewState = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
    let releases = embedded_changelog();
    state.ensure_defaults(releases);

    ui.vertical_centered(|ui| {
        ui.add_space(20.0);

        let mut card = theme.glass_frame(16.0);
        card.inner_margin = Margin::symmetric(36.0, 26.0);

        card.show(ui, |ui| {
            ui.set_max_width(580.0);

            // Header: Glowing Brand Icon Badge + Title + Clickable Version Subtitle
            ui.vertical_centered(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
                ui.painter().circle_filled(icon_rect.center(), 28.0, theme.accent_glow);
                ui.painter().circle_stroke(
                    icon_rect.center(),
                    28.0,
                    Stroke::new(1.5_f32, theme.border_accent),
                );
                let sparkle_rect = Rect::from_center_size(icon_rect.center(), vec2(30.0, 30.0));
                paint_icon(ui.painter(), Icon::Sparkle, sparkle_rect, theme.accent);

                ui.add_space(12.0);

                ui.label(
                    RichText::new("ECLIPSE MUSIC PLAYER")
                        .size(24.0)
                        .color(theme.text_primary)
                        .strong(),
                );

                let subtitle_text =
                    concat!("v", env!("CARGO_PKG_VERSION"), " · Audiophile Rust Edition");
                if render_accent_link(ui, subtitle_text, 13.5, Some("View release changelog"), theme) {
                    state.tab = AboutTab::Changelog;
                }

                ui.add_space(4.0);

                ui.label(
                    RichText::new(
                        "Ultra-low latency, bit-perfect music player crafted with Rust and egui.\nDesigned for pristine sound reproduction and seamless library exploration.",
                    )
                    .size(12.5)
                    .color(theme.text_secondary),
                );

                ui.add_space(14.0);

                let mut tab_key = match state.tab {
                    AboutTab::Overview => "overview".to_string(),
                    AboutTab::Changelog => "changelog".to_string(),
                };
                if segmented_pill_group(
                    ui,
                    &[("overview", "Overview"), ("changelog", "Changelog")],
                    &mut tab_key,
                    theme,
                ) {
                    state.tab = if tab_key == "changelog" {
                        AboutTab::Changelog
                    } else {
                        AboutTab::Overview
                    };
                }
            });

            ui.add_space(18.0);

            match state.tab {
                AboutTab::Overview => render_overview_tab(ui, theme),
                AboutTab::Changelog => render_changelog_tab(ui, theme, releases, &mut state),
            }
        });
    });

    ui.data_mut(|d| d.insert_temp(state_id, state));
}

fn render_overview_tab(ui: &mut Ui, theme: &Theme) {
    let warm_fg = readable_accent_fg(theme.accent_warm, theme.accent_glow);
    let accent_fg = readable_accent_fg(theme.accent, theme.card);

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        pill_badge(ui, "HI-RES LOSSLESS", theme.accent_glow, warm_fg);
        pill_badge(ui, "20Hz - 20kHz SPECTRUM", theme.card, accent_fg);
        pill_badge(ui, "SYNCED LRC LYRICS", theme.card, theme.text_primary);
        pill_badge(ui, "SMART PLAYLISTS", theme.card, theme.text_secondary);
        pill_badge(ui, "CJK ZERO-TOFU", theme.card, theme.text_secondary);
        pill_badge(ui, "FRAMELESS GLASS", theme.card, theme.text_muted);
    });

    ui.add_space(18.0);

    // Core Architecture Specs Card
    let arch_card = theme.card_frame(10.0);
    arch_card.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("CORE ARCHITECTURE")
                    .size(11.0)
                    .color(theme.text_muted)
                    .strong(),
            );
            ui.add_space(6.0);
            tech_row(
                ui,
                "Audio Pipeline",
                "rodio 0.19 · wasapi 0.28 · cpal · symphonia",
                theme,
            );
            tech_row(
                ui,
                "Metadata Engine",
                "lofty 0.21 (pure Rust tag decoder)",
                theme,
            );
            tech_row(
                ui,
                "GUI & Rendering",
                "egui 0.29.1 · glow OpenGL ES",
                theme,
            );
            tech_row(
                ui,
                "Local Database",
                "rusqlite 0.32 (bundled SQLite WAL)",
                theme,
            );
            tech_row(
                ui,
                "Lyrics & Romaji",
                "LRCLIB REST API · .lrc · lindera IPADIC",
                theme,
            );
        });
    });

    ui.add_space(14.0);

    // Acknowledgements Card
    let ack_card = theme.card_frame(10.0);
    ack_card.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("ACKNOWLEDGEMENTS")
                    .size(11.0)
                    .color(theme.text_muted)
                    .strong(),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Eclipse is an independent Rust reimplementation inspired by Umbra, originally created by Mersad Shahidi (@Bitologist).\n\nThe original project inspired the interface design, music-player concept, and overall user experience. The Rust implementation is independently developed and is not officially affiliated with the original author.",
                )
                .size(11.5)
                .color(theme.text_secondary),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Original project: https://github.com/sadult/umbra · MIT License")
                    .size(11.0)
                    .color(readable_accent_fg(theme.accent, theme.card)),
            );
        });
    });

    ui.add_space(14.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("License: MIT").size(11.5).color(theme.text_muted));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new("Platform: Windows x86_64")
                    .size(11.5)
                    .color(theme.text_muted),
            );
        });
    });
}

fn render_changelog_tab(
    ui: &mut Ui,
    theme: &Theme,
    releases: &[ChangelogRelease],
    state: &mut AboutViewState,
) {
    let scroll_h = (ui.available_height() - 48.0).clamp(180.0, 440.0);

    ScrollArea::vertical()
        .id_salt("about_changelog_scroll")
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);

            if releases.is_empty() {
                ui.label(
                    RichText::new("No changelog entries embedded.")
                        .size(12.0)
                        .color(theme.text_muted),
                );
                return;
            }

            for (idx, release) in releases.iter().enumerate() {
                render_release_card(ui, theme, release, idx == 0, state);
            }
        });

    ui.add_space(12.0);

    ui.vertical_centered(|ui| {
        if render_accent_link(ui, "View all releases on GitHub", 12.0, None, theme) {
            let releases_url = format!("{}/releases", crate::updater::GITHUB_REPO_URL);
            let _ = webbrowser::open(&releases_url);
        }
    });
}

fn render_accent_link(
    ui: &mut Ui,
    label: &str,
    font_size: f32,
    hover_text: Option<&str>,
    theme: &Theme,
) -> bool {
    let fg = readable_accent_fg(theme.accent, theme.surface);
    let mut btn = ui.add(
        egui::Button::new(RichText::new(label).size(font_size).color(fg).strong())
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE),
    );
    if btn.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().line_segment(
            [
                pos2(btn.rect.min.x + 4.0, btn.rect.max.y - 2.0),
                pos2(btn.rect.max.x - 4.0, btn.rect.max.y - 2.0),
            ],
            Stroke::new(1.0_f32, fg),
        );
    }
    if let Some(tip) = hover_text {
        btn = btn.on_hover_text(tip);
    }
    btn.clicked()
}

fn render_release_card(
    ui: &mut Ui,
    theme: &Theme,
    release: &ChangelogRelease,
    is_latest: bool,
    state: &mut AboutViewState,
) {
    let is_expanded = state.expanded_versions.contains(&release.version);
    let mut card = theme.card_frame(10.0);
    card.inner_margin = Margin::symmetric(14.0, 11.0);

    card.show(ui, |ui| {
        ui.set_width(ui.available_width());

        let (hdr_rect, hdr_resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), 24.0),
            Sense::click(),
        );
        if hdr_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if hdr_resp.clicked() {
            if is_expanded {
                state.expanded_versions.remove(&release.version);
            } else {
                state.expanded_versions.insert(release.version.clone());
            }
        }

        let (pill_bg, pill_fg) = if is_latest {
            (theme.accent, contrast_text_for(theme.accent))
        } else {
            (theme.bg_surface, theme.text_primary)
        };

        let mut hdr_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(hdr_rect)
                .layout(Layout::left_to_right(egui::Align::Center)),
        );
        pill_badge(&mut hdr_ui, &release.version, pill_bg, pill_fg);

        if is_latest {
            hdr_ui.add_space(6.0);
            pill_badge(
                &mut hdr_ui,
                "LATEST",
                theme.accent_glow,
                readable_accent_fg(theme.accent, theme.card),
            );
        }

        hdr_ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            let (chev_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            let chev_icon = if is_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            paint_icon(ui.painter(), chev_icon, chev_rect, theme.text_muted);

            if let Some(ref date) = release.date {
                ui.add_space(8.0);
                ui.label(RichText::new(date).size(11.5).color(theme.text_muted));
            }
        });

        if !is_expanded {
            return;
        }

        ui.add_space(8.0);

        const CATEGORY_ORDER: [ChangelogCategory; 4] = [
            ChangelogCategory::Added,
            ChangelogCategory::Improved,
            ChangelogCategory::Fixed,
            ChangelogCategory::Changed,
        ];

        for category in CATEGORY_ORDER {
            let cat_entries: Vec<&str> = release
                .entries
                .iter()
                .filter(|e| e.category == category)
                .map(|e| e.text.as_str())
                .collect();
            if cat_entries.is_empty() {
                continue;
            }

            let (chip_bg, chip_fg) = category_chip_colors(category, theme);
            pill_badge(ui, category.chip_label(), chip_bg, chip_fg);
            ui.add_space(4.0);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 5.0);
                for text in cat_entries {
                    ui.horizontal_top(|ui| {
                        ui.add_space(4.0);
                        ui.label(RichText::new("-").size(12.0).color(theme.text_muted).strong());
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(text).size(12.0).color(theme.text_secondary),
                            )
                            .wrap(),
                        );
                    });
                }
            });

            ui.add_space(8.0);
        }
    });
}

fn category_chip_colors(category: ChangelogCategory, theme: &Theme) -> (Color32, Color32) {
    match category {
        ChangelogCategory::Added => (
            theme.accent_glow,
            readable_accent_fg(theme.accent, theme.accent_glow),
        ),
        ChangelogCategory::Improved => (
            theme.bg_surface,
            readable_accent_fg(theme.accent_warm, theme.bg_surface),
        ),
        ChangelogCategory::Fixed => (theme.bg_surface, theme.text_primary),
        ChangelogCategory::Changed => (theme.bg_surface, theme.text_secondary),
    }
}

fn tech_row(ui: &mut Ui, label: &str, value: &str, theme: &Theme) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(11.5)
                .color(theme.text_secondary)
                .strong(),
        );
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).size(11.5).color(theme.text_muted));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_about_view_renders_overview_and_changelog_tabs_cleanly() {
        let ctx = egui::Context::default();
        let theme = Theme::eclipse_dark(None);
        let state_id = Id::new("eclipse_about_view_state");

        // 1. Default Overview tab renders cleanly
        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 720.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw_input.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_about(ui, &theme);
            });
        });

        let state_after_overview: AboutViewState =
            ctx.data(|d| d.get_temp(state_id)).expect("state initialized");
        assert!(state_after_overview.tab == AboutTab::Overview);
        let latest_ver = crate::ui::changelog::embedded_changelog()
            .first()
            .map(|r| r.version.as_str())
            .expect("embedded changelog has at least one release");
        assert!(state_after_overview.expanded_versions.contains(latest_ver));

        // 2. Switch to Changelog tab and render cleanly
        ctx.data_mut(|d| {
            let mut s: AboutViewState = d.get_temp(state_id).unwrap_or_default();
            s.tab = AboutTab::Changelog;
            d.insert_temp(state_id, s);
        });
        let _ = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_about(ui, &theme);
            });
        });
    }
}
