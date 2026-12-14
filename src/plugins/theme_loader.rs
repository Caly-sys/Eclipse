use crate::ui::theme::{contrast_text_for, parse_hex_color, Theme};
use egui::Color32;
use std::fs;
use std::path::Path;

fn lookup_value<'a>(
    root: &'a toml::Table,
    subtable: Option<&'a toml::Table>,
    keys: &[&'static str],
) -> Option<(&'static str, &'a toml::Value)> {
    for &key in keys {
        if let Some(val) = subtable.and_then(|t| t.get(key)) {
            return Some((key, val));
        }
        if let Some(val) = root.get(key) {
            return Some((key, val));
        }
    }
    None
}

fn parse_color_token(
    root: &toml::Table,
    colors: Option<&toml::Table>,
    keys: &[&'static str],
) -> Result<Option<Color32>, String> {
    let Some((key, val)) = lookup_value(root, colors, keys) else {
        return Ok(None);
    };
    let raw = val
        .as_str()
        .ok_or_else(|| format!("Theme token '{key}' must be a hex color string"))?;
    parse_hex_color(raw)
        .map(Some)
        .map_err(|e| format!("Invalid color for '{key}': {e}"))
}

fn parse_f32_token(
    root: &toml::Table,
    geometry: Option<&toml::Table>,
    keys: &[&'static str],
) -> Result<Option<f32>, String> {
    let Some((key, val)) = lookup_value(root, geometry, keys) else {
        return Ok(None);
    };
    let num = match val {
        toml::Value::Float(f) => *f as f32,
        toml::Value::Integer(i) => *i as f32,
        _ => return Err(format!("Theme token '{key}' must be a number")),
    };
    if !num.is_finite() || num < 0.0 {
        return Err(format!("Theme token '{key}' must be non-negative"));
    }
    Ok(Some(num))
}

fn parse_bool_token(
    root: &toml::Table,
    geometry: Option<&toml::Table>,
    keys: &[&'static str],
) -> Result<Option<bool>, String> {
    let Some((key, val)) = lookup_value(root, geometry, keys) else {
        return Ok(None);
    };
    val.as_bool()
        .map(Some)
        .ok_or_else(|| format!("Theme token '{key}' must be a boolean"))
}

/// Parses a partial or full `theme.toml` into Eclipse's `Theme` struct.
/// Any omitted token inherits from `Theme::eclipse_dark(None)`.
pub fn load_plugin_theme_from_str(toml_str: &str, fallback_name: &str) -> Result<Theme, String> {
    let root: toml::Table =
        toml::from_str(toml_str).map_err(|e| format!("Invalid theme.toml: {e}"))?;

    let colors = match root.get("colors") {
        Some(v) => Some(
            v.as_table()
                .ok_or_else(|| "'colors' section in theme.toml must be a table".to_string())?,
        ),
        None => None,
    };
    let geometry = match root.get("geometry") {
        Some(v) => Some(
            v.as_table()
                .ok_or_else(|| "'geometry' section in theme.toml must be a table".to_string())?,
        ),
        None => None,
    };

    let mut theme = Theme::eclipse_dark(None);

    if let Some(name) = root
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        theme.name = name.to_string();
    } else if !fallback_name.trim().is_empty() {
        theme.name = fallback_name.trim().to_string();
    }

    let bg_canvas = parse_color_token(&root, colors, &["background", "bg_canvas", "base"])?;
    if let Some(c) = bg_canvas {
        theme.bg_canvas = c;
    }

    let cli_canvas = parse_color_token(&root, colors, &["cli_canvas", "bg_cli_canvas"])?;
    if let Some(c) = cli_canvas {
        theme.bg_cli_canvas = c;
    } else if let Some(c) = bg_canvas {
        theme.bg_cli_canvas = c;
    }

    if let Some(c) = parse_color_token(&root, colors, &["vignette_top", "bg_vignette_top"])? {
        theme.bg_vignette_top = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["sidebar", "bg_sidebar"])? {
        theme.bg_sidebar = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["surface", "bg_surface"])? {
        theme.bg_surface = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["player_bar", "bg_player_bar"])? {
        theme.bg_player_bar = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["border", "border_frame"])? {
        theme.border_frame = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["text_primary"])? {
        theme.text_primary = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["text_secondary"])? {
        theme.text_secondary = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["text_muted"])? {
        theme.text_muted = c;
    }

    let accent = parse_color_token(&root, colors, &["accent"])?;
    if let Some(c) = accent {
        theme.accent = c;
    }

    let accent_hover = parse_color_token(&root, colors, &["accent_hover", "accent_muted"])?;
    if let Some(c) = accent_hover {
        theme.accent_muted = c;
    } else if let Some(c) = accent {
        theme.accent_muted = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 40);
    }

    let accent_text = parse_color_token(&root, colors, &["accent_text"])?;
    if let Some(c) = accent_text {
        theme.accent_text = c;
    } else if let Some(c) = accent {
        theme.accent_text = contrast_text_for(c);
    }

    let selection_bg = parse_color_token(&root, colors, &["selection_bg", "chip_active_bg"])?;
    if let Some(c) = selection_bg {
        theme.chip_active_bg = c;
    } else if let Some(c) = accent {
        theme.chip_active_bg = c;
    }

    let selection_fg = parse_color_token(&root, colors, &["selection_fg", "chip_active_fg"])?;
    if let Some(c) = selection_fg {
        theme.chip_active_fg = c;
    } else if accent.is_some() || selection_bg.is_some() {
        theme.chip_active_fg = contrast_text_for(theme.chip_active_bg);
    }

    let play_btn_bg = parse_color_token(&root, colors, &["play_btn_bg"])?;
    if let Some(c) = play_btn_bg {
        theme.play_btn_bg = c;
    } else if let Some(c) = accent {
        theme.play_btn_bg = c;
    }

    let play_btn_fg = parse_color_token(&root, colors, &["play_btn_fg"])?;
    if let Some(c) = play_btn_fg {
        theme.play_btn_fg = c;
    } else if accent.is_some() || play_btn_bg.is_some() {
        theme.play_btn_fg = contrast_text_for(theme.play_btn_bg);
    }

    if let Some(c) = parse_color_token(&root, colors, &["lyric_active"])? {
        theme.lyric_active = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["lyric_near"])? {
        theme.lyric_near = c;
    }
    if let Some(c) = parse_color_token(&root, colors, &["lyric_far"])? {
        theme.lyric_far = c;
    }

    if let Some(v) = parse_f32_token(&root, geometry, &["card_rounding"])? {
        theme.card_rounding = v;
    }
    if let Some(v) = parse_f32_token(&root, geometry, &["button_rounding"])? {
        theme.button_rounding = v;
    }
    if let Some(v) = parse_f32_token(&root, geometry, &["frame_border_width"])? {
        theme.frame_border_width = v;
    }
    if let Some(v) = parse_bool_token(&root, geometry, &["use_monospace_ui"])? {
        theme.use_monospace_ui = v;
    }
    if let Some(v) = parse_bool_token(&root, geometry, &["supports_cli_mode"])? {
        theme.supports_cli_mode = v;
    }

    let explicit_hover = parse_color_token(&root, colors, &["surface_hover"])?;
    theme.sync_compat_fields();
    if let Some(hover) = explicit_hover {
        theme.surface_hover = hover;
    }

    Ok(theme)
}

/// Reads and parses `path` into Eclipse's `Theme` struct.
pub fn load_plugin_theme_from_path(path: &Path, fallback_name: &str) -> Result<Theme, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    load_plugin_theme_from_str(&raw, fallback_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_partial_theme_inherits_dark_defaults_and_parses_rgba() {
        let base = Theme::eclipse_dark(None);
        let toml = r##"
[colors]
background = "#10141C"
surface = "#18202c"
accent = "#ff6b8b"
accent_hover = "#ff6b8b40"
"##;
        let theme = load_plugin_theme_from_str(toml, "Rose Night").expect("partial theme");
        assert_eq!(theme.name, "Rose Night");
        assert_eq!(theme.bg_canvas, Color32::from_rgb(0x10, 0x14, 0x1C));
        assert_eq!(theme.bg_surface, Color32::from_rgb(0x18, 0x20, 0x2C));
        assert_eq!(theme.accent, Color32::from_rgb(0xFF, 0x6B, 0x8B));
        assert_eq!(
            theme.accent_muted,
            Color32::from_rgba_unmultiplied(0xFF, 0x6B, 0x8B, 0x40)
        );
        // Omitted tokens inherit from Eclipse Dark (zero white surfaces)
        assert_eq!(theme.bg_sidebar, base.bg_sidebar);
        assert_eq!(theme.text_primary, base.text_primary);
        assert_eq!(theme.border_frame, base.border_frame);
        assert_eq!(theme.chip_active_bg, theme.accent);
    }

    #[test]
    fn test_invalid_hex_returns_error_without_panicking() {
        let bad_hex = r##"
[colors]
accent = "#ZZZZZZ"
"##;
        let err = load_plugin_theme_from_str(bad_hex, "Broken").unwrap_err();
        assert!(err.contains("Invalid color for 'accent'"));

        let non_ascii = "accent = \"#\u{1F600}\u{1F600}\u{1F600}\"\n";
        let err2 = load_plugin_theme_from_str(non_ascii, "Broken").unwrap_err();
        assert!(err2.contains("Invalid color for 'accent'"));
    }
}
