use egui::{Color32, FontFamily, FontId, Frame, Margin, Rounding, Stroke};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

mod hex_color {
    use egui::Color32;
    use serde::{self, Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(color: &Color32, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if color.a() == 255 {
            serializer.serialize_str(&format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b()))
        } else {
            serializer.serialize_str(&format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                color.r(),
                color.g(),
                color.b(),
                color.a()
            ))
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Color32, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        parse_hex_color(&raw).map_err(serde::de::Error::custom)
    }

    pub fn parse_hex_color(raw: &str) -> Result<Color32, String> {
        let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        if !hex.is_ascii() {
            return Err(format!("expected ASCII hex color, got '{raw}'"));
        }
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                let g = u8::from_str_radix(&hex[2..4], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                let b = u8::from_str_radix(&hex[4..6], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                Ok(Color32::from_rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                let g = u8::from_str_radix(&hex[2..4], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                let b = u8::from_str_radix(&hex[4..6], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                let a = u8::from_str_radix(&hex[6..8], 16).map_err(|e| format!("invalid hex color '{raw}': {e}"))?;
                Ok(Color32::from_rgba_unmultiplied(r, g, b, a))
            }
            _ => Err(format!("expected #RRGGBB or #RRGGBBAA hex color, got '{raw}'")),
        }
    }
}

pub fn parse_hex_color(raw: &str) -> Result<Color32, String> {
    hex_color::parse_hex_color(raw)
}

/// Token-driven Theme Engine for Eclipse.
/// Covers semantic colors, geometry, monospace/CLI mode capabilities, and TOML overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub name: String,

    // Semantic Colors
    #[serde(with = "hex_color")]
    pub bg_canvas: Color32,
    #[serde(with = "hex_color")]
    pub bg_cli_canvas: Color32,
    #[serde(with = "hex_color")]
    pub bg_vignette_top: Color32,
    #[serde(with = "hex_color")]
    pub bg_sidebar: Color32,
    #[serde(with = "hex_color")]
    pub bg_surface: Color32,
    #[serde(with = "hex_color")]
    pub bg_player_bar: Color32,
    #[serde(with = "hex_color")]
    pub border_frame: Color32,
    #[serde(with = "hex_color")]
    pub text_primary: Color32,
    #[serde(with = "hex_color")]
    pub text_secondary: Color32,
    #[serde(with = "hex_color")]
    pub text_muted: Color32,
    #[serde(with = "hex_color")]
    pub accent: Color32,
    #[serde(with = "hex_color")]
    pub accent_muted: Color32,
    #[serde(with = "hex_color")]
    pub accent_text: Color32,
    #[serde(with = "hex_color")]
    pub chip_active_bg: Color32,
    #[serde(with = "hex_color")]
    pub chip_active_fg: Color32,
    #[serde(with = "hex_color")]
    pub play_btn_bg: Color32,
    #[serde(with = "hex_color")]
    pub play_btn_fg: Color32,
    #[serde(with = "hex_color")]
    pub lyric_active: Color32,
    #[serde(with = "hex_color")]
    pub lyric_near: Color32,
    #[serde(with = "hex_color")]
    pub lyric_far: Color32,
    #[serde(skip)]
    pub lyric_upcoming: Option<Color32>,

    // Geometry & Behavior
    pub card_rounding: f32,
    pub button_rounding: f32,
    pub frame_border_width: f32,
    pub use_monospace_ui: bool,
    pub supports_cli_mode: bool,

    // Legacy compatibility fields synchronized from semantic tokens
    #[serde(skip)]
    pub bg: Color32,
    #[serde(skip)]
    pub surface: Color32,
    #[serde(skip)]
    pub surface_hover: Color32,
    #[serde(skip)]
    pub card: Color32,
    #[serde(skip)]
    pub border: Color32,
    #[serde(skip)]
    pub border_accent: Color32,
    #[serde(skip)]
    pub accent_glow: Color32,
    #[serde(skip)]
    pub accent_warm: Color32,
}

fn lighten(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
        c.a(),
    )
}

impl Default for Theme {
    fn default() -> Self {
        let mut t = Self {
            name: "Eclipse Dark".to_string(),
            bg_canvas: Color32::from_rgb(29, 33, 41),
            bg_cli_canvas: Color32::from_rgb(29, 33, 41),
            bg_vignette_top: Color32::from_rgb(18, 21, 26),
            bg_sidebar: Color32::from_rgb(22, 26, 32),
            bg_surface: Color32::from_rgb(37, 42, 52),
            bg_player_bar: Color32::from_rgb(18, 21, 26),
            border_frame: Color32::from_rgb(38, 43, 53),
            text_primary: Color32::from_rgb(240, 242, 246),
            text_secondary: Color32::from_rgb(168, 174, 188),
            text_muted: Color32::from_rgb(118, 124, 138),
            accent: Color32::from_rgb(156, 108, 255),
            accent_muted: Color32::from_rgba_unmultiplied(156, 108, 255, 34),
            accent_text: Color32::from_rgb(16, 18, 22),
            chip_active_bg: Color32::from_rgb(156, 108, 255),
            chip_active_fg: Color32::from_rgb(16, 18, 22),
            play_btn_bg: Color32::from_rgb(156, 108, 255),
            play_btn_fg: contrast_text_for(Color32::from_rgb(156, 108, 255)),
            lyric_active: Color32::from_rgb(240, 242, 246),
            lyric_near: Color32::from_rgb(176, 182, 196),
            lyric_far: Color32::from_rgb(112, 118, 132),
            lyric_upcoming: None,
            card_rounding: 8.0,
            button_rounding: 8.0,
            frame_border_width: 0.0,
            use_monospace_ui: false,
            supports_cli_mode: false,
            bg: Color32::from_rgb(18, 21, 26),
            surface: Color32::from_rgb(22, 26, 32),
            surface_hover: Color32::from_rgb(47, 53, 66),
            card: Color32::from_rgb(37, 42, 52),
            border: Color32::from_rgb(38, 43, 53),
            border_accent: Color32::from_rgba_premultiplied(156, 108, 255, 50),
            accent_glow: Color32::from_rgba_premultiplied(156, 108, 255, 25),
            accent_warm: Color32::from_rgb(240, 242, 246),
        };
        t.sync_compat_fields();
        t
    }
}

/// Returns crisp off-white or near-black foreground text depending on background perceived luminance.
pub fn contrast_text_for(bg: Color32) -> Color32 {
    let lum = 0.299_f32 * bg.r() as f32 + 0.587_f32 * bg.g() as f32 + 0.114_f32 * bg.b() as f32;
    if lum >= 150.0 {
        Color32::from_rgb(17, 17, 20)
    } else {
        Color32::from_rgb(244, 244, 246)
    }
}

/// Keeps `accent` as foreground text/icon color when contrast against `surface` is sufficient,
/// falling back to `contrast_text_for(surface)` for very dark/light custom accents.
pub fn readable_accent_fg(accent: Color32, surface: Color32) -> Color32 {
    let lum =
        |c: Color32| 0.299_f32 * c.r() as f32 + 0.587_f32 * c.g() as f32 + 0.114_f32 * c.b() as f32;
    if (lum(accent) - lum(surface)).abs() < 65.0 {
        contrast_text_for(surface)
    } else {
        accent
    }
}

impl Theme {
    /// Synchronizes legacy compatibility fields from the semantic token fields.
    pub fn sync_compat_fields(&mut self) {
        self.bg = self.bg_player_bar;
        self.surface = self.bg_sidebar;
        self.card = self.bg_surface;
        self.surface_hover = if self.bg_surface == Color32::from_rgb(37, 42, 52) {
            Color32::from_rgb(47, 53, 66)
        } else {
            lighten(self.bg_surface, 12)
        };
        self.border = self.border_frame;
        self.border_accent =
            Color32::from_rgba_premultiplied(self.accent.r(), self.accent.g(), self.accent.b(), 50);
        self.accent_glow =
            Color32::from_rgba_premultiplied(self.accent.r(), self.accent.g(), self.accent.b(), 25);
        self.accent_warm = self.text_primary;
    }

    pub fn ui_font(&self, size: f32) -> FontId {
        if self.use_monospace_ui {
            FontId::new(size, FontFamily::Monospace)
        } else {
            FontId::new(size, FontFamily::Proportional)
        }
    }

    pub fn player_bar_border(&self) -> Color32 {
        if self.supports_cli_mode
            && self.name.eq_ignore_ascii_case("Crimson Terminal")
            && self.border_frame == Color32::from_rgb(90, 42, 44)
        {
            Color32::from_rgb(107, 48, 51) // #6B3033
        } else {
            self.border_frame
        }
    }

    /// Parse `#RRGGBB` hex string into RGB byte triplet.
    pub fn parse_hex_rgb(raw: &str) -> Result<[u8; 3], String> {
        let c = hex_color::parse_hex_color(raw)?;
        Ok([c.r(), c.g(), c.b()])
    }

    /// Apply optional user Terminal Theme (for CLI-capable themes) and Lyrics color overrides.
    pub fn apply_color_overrides(
        &mut self,
        terminal: &crate::config::TerminalColorOverrides,
        lyrics: &crate::config::LyricsColorOverrides,
    ) {
        if terminal.is_empty() && lyrics.is_empty() {
            self.lyric_upcoming = None;
            return;
        }
        if self.supports_cli_mode {
            if let Some([r, g, b]) = terminal.canvas_bg {
                self.bg_cli_canvas = Color32::from_rgb(r, g, b);
                self.bg_vignette_top = Color32::from_rgb(r / 3, g / 3, b / 3);
            }
            if let Some([r, g, b]) = terminal.player_bar_bg {
                self.bg_player_bar = Color32::from_rgb(r, g, b);
            }
            if let Some([r, g, b]) = terminal.accent {
                let acc = Color32::from_rgb(r, g, b);
                self.accent = acc;
                self.accent_muted = Color32::from_rgb(
                    (r as f32 * 0.78).round() as u8,
                    (g as f32 * 0.78).round() as u8,
                    (b as f32 * 0.78).round() as u8,
                );
                self.accent_text = contrast_text_for(acc);
            }
            if let Some([r, g, b]) = terminal.border {
                self.border_frame = Color32::from_rgb(r, g, b);
            }
            if let Some([r, g, b]) = terminal.text_primary {
                self.text_primary = Color32::from_rgb(r, g, b);
            }
        }

        if let Some([r, g, b]) = lyrics.active_color {
            self.lyric_active = Color32::from_rgb(r, g, b);
        }
        self.lyric_upcoming = lyrics
            .upcoming_color
            .map(|[r, g, b]| Color32::from_rgb(r, g, b));
        if let Some([r, g, b]) = lyrics.inactive_color {
            let near = Color32::from_rgb(r, g, b);
            self.lyric_near = near;
            self.lyric_far = Color32::from_rgb(
                (r as f32 * 0.65).round() as u8,
                (g as f32 * 0.65).round() as u8,
                (b as f32 * 0.65).round() as u8,
            );
        }

        self.sync_compat_fields();
    }

    pub fn is_eclipse_dark_name(name: &str) -> bool {
        let lower = name.trim().to_ascii_lowercase();
        lower.is_empty() || lower == "eclipse" || lower == "eclipse dark"
    }

    /// Returns the 6 curated built-in presets in display order.
    pub fn builtin_presets() -> Vec<Self> {
        vec![
            Self::eclipse_dark(None),
            Self::crimson_terminal(),
            Self::slate_blue_terminal(),
            Self::obsidian_mono(),
            Self::gruvbox_warm(),
            Self::nord_frost(),
        ]
    }

    pub fn eclipse_dark(custom_accent: Option<[u8; 3]>) -> Self {
        let accent = custom_accent
            .map(|[r, g, b]| Color32::from_rgb(r, g, b))
            .unwrap_or(Color32::from_rgb(156, 108, 255));
        let mut t = Self {
            accent,
            accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
            accent_text: contrast_text_for(accent),
            chip_active_bg: accent,
            chip_active_fg: contrast_text_for(accent),
            play_btn_bg: accent,
            play_btn_fg: contrast_text_for(accent),
            ..Self::default()
        };
        t.sync_compat_fields();
        t
    }

    pub fn crimson_terminal() -> Self {
        let mut t = Self {
            name: "Crimson Terminal".to_string(),
            bg_canvas: Color32::from_rgb(0, 0, 0),             // #000000
            bg_cli_canvas: Color32::from_rgb(89, 38, 40),      // #592628
            bg_vignette_top: Color32::from_rgb(18, 8, 9),      // #120809
            bg_sidebar: Color32::from_rgb(0, 0, 0),            // #000000
            bg_surface: Color32::from_rgb(20, 10, 11),         // #140A0B
            bg_player_bar: Color32::from_rgb(78, 32, 34),      // #4E2022
            border_frame: Color32::from_rgb(90, 42, 44),       // #5A2A2C
            text_primary: Color32::from_rgb(242, 236, 228),    // #F2ECE4
            text_secondary: Color32::from_rgb(201, 181, 174),  // #C9B5AE
            text_muted: Color32::from_rgb(140, 114, 107),      // #8C726B
            accent: Color32::from_rgb(229, 181, 82),           // #E5B552
            accent_muted: Color32::from_rgb(197, 155, 67),     // #C59B43
            accent_text: Color32::from_rgb(18, 8, 9),          // #120809
            chip_active_bg: Color32::from_rgb(242, 236, 228),  // #F2ECE4
            chip_active_fg: Color32::from_rgb(0, 0, 0),        // #000000
            play_btn_bg: Color32::from_rgb(242, 236, 228),     // #F2ECE4
            play_btn_fg: Color32::from_rgb(18, 8, 9),          // #120809
            lyric_active: Color32::from_rgb(242, 236, 228),    // #F2ECE4
            lyric_near: Color32::from_rgb(184, 152, 148),      // #B89894
            lyric_far: Color32::from_rgb(110, 68, 70),         // #6E4446
            card_rounding: 0.0,
            button_rounding: 1.0,
            frame_border_width: 1.0,
            use_monospace_ui: true,
            supports_cli_mode: true,
            ..Self::default()
        };
        t.sync_compat_fields();
        t.surface_hover = Color32::from_rgb(42, 18, 20);
        t
    }

    pub fn slate_blue_terminal() -> Self {
        let accent_muted = Color32::from_rgb(70, 101, 132); // #466584
        let mut t = Self {
            name: "Slate Blue Terminal".to_string(),
            bg_canvas: Color32::from_rgb(11, 13, 16),          // #0B0D10
            bg_cli_canvas: Color32::from_rgb(18, 23, 30),      // #12171E
            bg_vignette_top: Color32::from_rgb(10, 13, 18),    // #0A0D12
            bg_sidebar: Color32::from_rgb(11, 13, 16),         // #0B0D10
            bg_surface: Color32::from_rgb(20, 23, 27),         // #14171B
            bg_player_bar: Color32::from_rgb(20, 23, 27),      // #14171B
            border_frame: Color32::from_rgb(39, 50, 64),       // #273240
            text_primary: Color32::from_rgb(232, 238, 245),    // #E8EEF5
            text_secondary: Color32::from_rgb(169, 184, 201),  // #A9B8C9
            text_muted: Color32::from_rgb(108, 125, 146),      // #6C7D92
            accent: Color32::from_rgb(90, 127, 163),           // #5A7FA3
            accent_muted,
            accent_text: contrast_text_for(accent_muted),
            chip_active_bg: Color32::from_rgb(232, 238, 245),  // #E8EEF5
            chip_active_fg: Color32::from_rgb(11, 13, 16),     // #0B0D10
            play_btn_bg: Color32::from_rgb(232, 238, 245),     // #E8EEF5
            play_btn_fg: Color32::from_rgb(17, 17, 20),        // #111114
            lyric_active: Color32::from_rgb(111, 163, 216),    // #6FA3D8
            lyric_near: Color32::from_rgb(169, 184, 201),      // #A9B8C9
            lyric_far: Color32::from_rgb(78, 94, 113),         // #4E5E71
            card_rounding: 0.0,
            button_rounding: 1.0,
            frame_border_width: 1.0,
            use_monospace_ui: true,
            supports_cli_mode: true,
            ..Self::default()
        };
        t.sync_compat_fields();
        t.surface_hover = Color32::from_rgb(28, 35, 44);
        t
    }

    pub fn obsidian_mono() -> Self {
        let mut t = Self {
            name: "Obsidian Mono".to_string(),
            bg_canvas: Color32::from_rgb(10, 10, 12),          // #0A0A0C
            bg_cli_canvas: Color32::from_rgb(10, 10, 12),
            bg_vignette_top: Color32::from_rgb(6, 6, 8),
            bg_sidebar: Color32::from_rgb(10, 10, 12),         // #0A0A0C
            bg_surface: Color32::from_rgb(20, 20, 24),         // #141418
            bg_player_bar: Color32::from_rgb(10, 10, 12),      // #0A0A0C
            border_frame: Color32::from_rgb(38, 38, 44),       // #26262C
            text_primary: Color32::from_rgb(244, 244, 245),    // #F4F4F5
            text_secondary: Color32::from_rgb(161, 161, 170),  // #A1A1AA
            text_muted: Color32::from_rgb(113, 113, 122),      // #71717A
            accent: Color32::from_rgb(244, 244, 245),          // #F4F4F5
            accent_muted: Color32::from_rgb(212, 212, 216),
            accent_text: Color32::from_rgb(10, 10, 12),
            chip_active_bg: Color32::from_rgb(244, 244, 245),
            chip_active_fg: Color32::from_rgb(10, 10, 12),
            play_btn_bg: Color32::from_rgb(244, 244, 245),
            play_btn_fg: Color32::from_rgb(10, 10, 12),
            lyric_active: Color32::from_rgb(244, 244, 245),
            lyric_near: Color32::from_rgb(161, 161, 170),
            lyric_far: Color32::from_rgb(82, 82, 91),
            card_rounding: 0.0,
            button_rounding: 2.0,
            frame_border_width: 1.0,
            use_monospace_ui: false,
            supports_cli_mode: false,
            ..Self::default()
        };
        t.sync_compat_fields();
        t
    }

    pub fn gruvbox_warm() -> Self {
        let mut t = Self {
            name: "Gruvbox Warm".to_string(),
            bg_canvas: Color32::from_rgb(40, 40, 40),          // #282828
            bg_cli_canvas: Color32::from_rgb(40, 40, 40),
            bg_vignette_top: Color32::from_rgb(29, 32, 33),
            bg_sidebar: Color32::from_rgb(29, 32, 33),         // #1D2021
            bg_surface: Color32::from_rgb(50, 48, 47),         // #32302F
            bg_player_bar: Color32::from_rgb(29, 32, 33),      // #1D2021
            border_frame: Color32::from_rgb(80, 73, 69),       // #504945
            text_primary: Color32::from_rgb(235, 219, 178),    // #EBDBB2
            text_secondary: Color32::from_rgb(189, 174, 147),  // #BDAE93
            text_muted: Color32::from_rgb(146, 131, 116),      // #928374
            accent: Color32::from_rgb(215, 153, 33),           // #D79921
            accent_muted: Color32::from_rgb(181, 118, 20),     // #B57614
            accent_text: Color32::from_rgb(29, 32, 33),
            chip_active_bg: Color32::from_rgb(215, 153, 33),
            chip_active_fg: Color32::from_rgb(29, 32, 33),
            play_btn_bg: Color32::from_rgb(215, 153, 33),
            play_btn_fg: Color32::from_rgb(29, 32, 33),
            lyric_active: Color32::from_rgb(235, 219, 178),
            lyric_near: Color32::from_rgb(189, 174, 147),
            lyric_far: Color32::from_rgb(124, 111, 100),
            card_rounding: 4.0,
            button_rounding: 4.0,
            frame_border_width: 0.0,
            use_monospace_ui: false,
            supports_cli_mode: false,
            ..Self::default()
        };
        t.sync_compat_fields();
        t
    }

    pub fn nord_frost() -> Self {
        let mut t = Self {
            name: "Nord Frost".to_string(),
            bg_canvas: Color32::from_rgb(59, 66, 82),          // #3B4252
            bg_cli_canvas: Color32::from_rgb(59, 66, 82),
            bg_vignette_top: Color32::from_rgb(46, 52, 64),
            bg_sidebar: Color32::from_rgb(46, 52, 64),         // #2E3440
            bg_surface: Color32::from_rgb(67, 76, 94),         // #434C5E
            bg_player_bar: Color32::from_rgb(46, 52, 64),      // #2E3440
            border_frame: Color32::from_rgb(76, 86, 106),      // #4C566A
            text_primary: Color32::from_rgb(236, 239, 244),    // #ECEFF4
            text_secondary: Color32::from_rgb(216, 222, 233),  // #D8DEE9
            text_muted: Color32::from_rgb(129, 161, 193),      // #81A1C1
            accent: Color32::from_rgb(136, 192, 208),          // #88C0D0
            accent_muted: Color32::from_rgb(94, 129, 172),     // #5E81AC
            accent_text: Color32::from_rgb(46, 52, 64),
            chip_active_bg: Color32::from_rgb(136, 192, 208),
            chip_active_fg: Color32::from_rgb(46, 52, 64),
            play_btn_bg: Color32::from_rgb(136, 192, 208),
            play_btn_fg: Color32::from_rgb(46, 52, 64),
            lyric_active: Color32::from_rgb(236, 239, 244),
            lyric_near: Color32::from_rgb(216, 222, 233),
            lyric_far: Color32::from_rgb(129, 161, 193),
            card_rounding: 8.0,
            button_rounding: 6.0,
            frame_border_width: 0.0,
            use_monospace_ui: false,
            supports_cli_mode: false,
            ..Self::default()
        };
        t.sync_compat_fields();
        t
    }

    pub fn from_name(name: &str, custom_accent: Option<[u8; 3]>) -> Self {
        let accent_override = custom_accent.map(|[r, g, b]| Color32::from_rgb(r, g, b));
        let lower = name.trim().to_ascii_lowercase();

        match lower.as_str() {
            "crimson terminal" | "crimson" => Self::crimson_terminal(),
            "slate blue terminal" | "slate blue" | "slate" => Self::slate_blue_terminal(),
            "obsidian mono" => Self::obsidian_mono(),
            "gruvbox warm" | "gruvbox" => Self::gruvbox_warm(),
            "nord frost" | "nord" => Self::nord_frost(),
            // Legacy theme names preserved for existing settings/tests
            "obsidian" => {
                let accent = accent_override.unwrap_or(Color32::from_rgb(156, 108, 255));
                let mut t = Self {
                    name: "Obsidian".to_string(),
                    bg_player_bar: Color32::from_rgb(10, 11, 14),
                    bg_sidebar: Color32::from_rgb(16, 18, 23),
                    bg_canvas: Color32::from_rgb(21, 24, 31),
                    bg_cli_canvas: Color32::from_rgb(21, 24, 31),
                    bg_vignette_top: Color32::from_rgb(10, 11, 14),
                    bg_surface: Color32::from_rgb(30, 34, 43),
                    border_frame: Color32::from_rgb(28, 32, 40),
                    accent,
                    accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
                    chip_active_bg: accent,
                    play_btn_bg: accent,
                    ..Self::default()
                };
                t.sync_compat_fields();
                t
            }
            "glacier" => {
                let accent = accent_override.unwrap_or(Color32::from_rgb(100, 181, 246));
                let mut t = Self {
                    name: "Glacier".to_string(),
                    bg_player_bar: Color32::from_rgb(16, 23, 32),
                    bg_sidebar: Color32::from_rgb(22, 31, 43),
                    bg_canvas: Color32::from_rgb(29, 40, 54),
                    bg_cli_canvas: Color32::from_rgb(29, 40, 54),
                    bg_vignette_top: Color32::from_rgb(16, 23, 32),
                    bg_surface: Color32::from_rgb(38, 52, 70),
                    border_frame: Color32::from_rgb(37, 51, 68),
                    accent,
                    accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
                    chip_active_bg: accent,
                    play_btn_bg: accent,
                    ..Self::default()
                };
                t.sync_compat_fields();
                t
            }
            "nebula" => {
                let accent = accent_override.unwrap_or(Color32::from_rgb(179, 136, 255));
                let mut t = Self {
                    name: "Nebula".to_string(),
                    bg_player_bar: Color32::from_rgb(19, 18, 32),
                    bg_sidebar: Color32::from_rgb(25, 24, 41),
                    bg_canvas: Color32::from_rgb(33, 32, 54),
                    bg_cli_canvas: Color32::from_rgb(33, 32, 54),
                    bg_vignette_top: Color32::from_rgb(19, 18, 32),
                    bg_surface: Color32::from_rgb(43, 42, 69),
                    border_frame: Color32::from_rgb(41, 40, 66),
                    accent,
                    accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
                    chip_active_bg: accent,
                    play_btn_bg: accent,
                    ..Self::default()
                };
                t.sync_compat_fields();
                t
            }
            "verdant" => {
                let accent = accent_override.unwrap_or(Color32::from_rgb(105, 240, 174));
                let mut t = Self {
                    name: "Verdant".to_string(),
                    bg_player_bar: Color32::from_rgb(16, 25, 22),
                    bg_sidebar: Color32::from_rgb(21, 33, 29),
                    bg_canvas: Color32::from_rgb(27, 42, 37),
                    bg_cli_canvas: Color32::from_rgb(27, 42, 37),
                    bg_vignette_top: Color32::from_rgb(16, 25, 22),
                    bg_surface: Color32::from_rgb(36, 55, 49),
                    border_frame: Color32::from_rgb(35, 53, 47),
                    accent,
                    accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
                    chip_active_bg: accent,
                    play_btn_bg: accent,
                    ..Self::default()
                };
                t.sync_compat_fields();
                t
            }
            "ember" => {
                let accent = accent_override.unwrap_or(Color32::from_rgb(255, 82, 82));
                let mut t = Self {
                    name: "Ember".to_string(),
                    bg_player_bar: Color32::from_rgb(26, 19, 19),
                    bg_sidebar: Color32::from_rgb(33, 24, 24),
                    bg_canvas: Color32::from_rgb(41, 30, 30),
                    bg_cli_canvas: Color32::from_rgb(41, 30, 30),
                    bg_vignette_top: Color32::from_rgb(26, 19, 19),
                    bg_surface: Color32::from_rgb(53, 39, 39),
                    border_frame: Color32::from_rgb(51, 37, 37),
                    accent,
                    accent_muted: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34),
                    chip_active_bg: accent,
                    play_btn_bg: accent,
                    ..Self::default()
                };
                t.sync_compat_fields();
                t
            }
            _ => Self::eclipse_dark(custom_accent),
        }
    }

    pub fn themes_dir() -> PathBuf {
        let dir = crate::config::app_data_dir().join("themes");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub fn load_theme_from_toml(toml_str: &str, fallback_name: &str) -> Result<Self, toml::de::Error> {
        let mut theme: Theme = toml::from_str(toml_str)?;
        if theme.name.trim().is_empty() || theme.name == "Eclipse Dark" {
            let trimmed_fallback = fallback_name.trim();
            if !trimmed_fallback.is_empty() {
                theme.name = trimmed_fallback.to_string();
            }
        }
        theme.sync_compat_fields();
        Ok(theme)
    }

    pub fn load_custom_themes_from_dir(dir: &Path) -> Vec<Self> {
        let mut themes = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return themes;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("toml")))
            .collect();
        paths.sort();

        for path in paths {
            let fallback_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Custom")
                .to_string();
            match fs::read_to_string(&path) {
                Ok(content) => match Self::load_theme_from_toml(&content, &fallback_name) {
                    Ok(theme) => themes.push(theme),
                    Err(err) => {
                        eprintln!("[WARN] Ignoring invalid theme TOML '{}': {}", path.display(), err);
                    }
                },
                Err(err) => {
                    eprintln!("[WARN] Failed to read theme TOML '{}': {}", path.display(), err);
                }
            }
        }
        themes
    }

    pub fn all_themes(custom_themes: &[Self]) -> Vec<Self> {
        let mut list = Self::builtin_presets();
        for custom in custom_themes {
            if let Some(existing) = list.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&custom.name)) {
                *existing = custom.clone();
            } else {
                list.push(custom.clone());
            }
        }
        list
    }

    pub fn resolve_theme(name: &str, custom_accent: Option<[u8; 3]>, custom_themes: &[Self]) -> Self {
        let query = name.trim();
        let lower = query.to_ascii_lowercase();

        if let Some(custom) = custom_themes.iter().find(|t| t.name.eq_ignore_ascii_case(query)) {
            return custom.clone();
        }
        if let Some(preset) = Self::builtin_presets()
            .into_iter()
            .find(|t| t.name.eq_ignore_ascii_case(query) || t.name.to_ascii_lowercase().starts_with(&lower))
        {
            if Self::is_eclipse_dark_name(&preset.name) {
                return Self::eclipse_dark(custom_accent);
            }
            return preset;
        }
        Self::from_name(query, custom_accent)
    }

    /// Clean flat matte frame for structural panels (sidebar, playerbar, header bars)
    pub fn glass_frame(&self, rounding: f32) -> Frame {
        let stroke = if self.frame_border_width > 0.0 {
            Stroke::new(self.frame_border_width, self.border_frame)
        } else {
            Stroke::NONE
        };
        Frame {
            inner_margin: Margin::same(12.0_f32),
            outer_margin: Margin::ZERO,
            rounding: Rounding::same(if self.card_rounding == 0.0 { 0.0 } else { rounding }),
            fill: self.surface,
            stroke,
            shadow: egui::epaint::Shadow::NONE,
        }
    }

    /// Elevated card frame for track cards, list containers, and popovers
    pub fn card_frame(&self, rounding: f32) -> Frame {
        let stroke = if self.frame_border_width > 0.0 {
            Stroke::new(self.frame_border_width, self.border_frame)
        } else {
            Stroke::NONE
        };
        Frame {
            inner_margin: Margin::same(12.0_f32),
            outer_margin: Margin::ZERO,
            rounding: Rounding::same(if self.card_rounding == 0.0 { 0.0 } else { rounding }),
            fill: self.card,
            stroke,
            shadow: egui::epaint::Shadow::NONE,
        }
    }

    /// Standard pill badge frame for lossless, hi-res, and format tags
    pub fn badge_frame(&self, bg: Color32, border: Color32) -> Frame {
        let stroke = if border != Color32::TRANSPARENT {
            Stroke::new(1.0_f32, border)
        } else {
            Stroke::NONE
        };
        Frame {
            inner_margin: Margin::symmetric(6.0_f32, 2.0_f32),
            outer_margin: Margin::ZERO,
            rounding: Rounding::same(if self.button_rounding <= 2.0 { self.button_rounding } else { 10.0_f32 }),
            fill: bg,
            stroke,
            shadow: egui::epaint::Shadow::NONE,
        }
    }

    /// Application canvas frame
    pub fn panel_frame(&self) -> Frame {
        self.panel_frame_with_state(true)
    }

    /// Application canvas frame adapting to floating (rounded corners with dark seam)
    /// or maximized/fullscreen (flush square edges)
    pub fn panel_frame_with_state(&self, is_floating: bool) -> Frame {
        let (rounding, stroke) = if is_floating {
            let r = if self.frame_border_width > 0.0 {
                self.card_rounding
            } else {
                12.0_f32
            };
            (
                Rounding::same(r),
                Stroke::new(1.0_f32, self.border),
            )
        } else {
            (Rounding::ZERO, Stroke::NONE)
        };

        Frame {
            inner_margin: Margin::ZERO,
            outer_margin: Margin::ZERO,
            rounding,
            fill: self.bg,
            stroke,
            shadow: egui::epaint::Shadow::NONE,
        }
    }

    /// Derives the active dynamic BentoPalette for this theme and its accent.
    pub fn bento_palette(&self) -> crate::ui::bento_theme::BentoPalette {
        crate::ui::bento_theme::BentoPalette::from_theme(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_eclipse_theme_tokens() {
        let theme = Theme::from_name("Eclipse", None);
        assert_eq!(theme.bg, Color32::from_rgb(18, 21, 26));
        assert_eq!(theme.surface, Color32::from_rgb(22, 26, 32));
        assert_eq!(theme.surface_hover, Color32::from_rgb(47, 53, 66));
        assert_eq!(theme.card, Color32::from_rgb(37, 42, 52));
        assert_eq!(theme.border, Color32::from_rgb(38, 43, 53));
        assert_eq!(theme.border_accent, Color32::from_rgba_premultiplied(156, 108, 255, 50));
        assert_eq!(theme.accent, Color32::from_rgb(156, 108, 255));
        assert_eq!(theme.accent_glow, Color32::from_rgba_premultiplied(156, 108, 255, 25));
        assert_eq!(theme.accent_warm, Color32::from_rgb(240, 242, 246));
        assert_eq!(theme.text_primary, Color32::from_rgb(240, 242, 246));
        assert_eq!(theme.text_secondary, Color32::from_rgb(168, 174, 188));
        assert_eq!(theme.text_muted, Color32::from_rgb(118, 124, 138));
    }

    #[test]
    fn test_theme_frames_helper_methods() {
        let theme = Theme::from_name("Eclipse", None);

        let glass = theme.glass_frame(12.0);
        assert_eq!(glass.fill, theme.surface);
        assert_eq!(glass.stroke, Stroke::NONE);
        assert_eq!(glass.rounding, Rounding::same(12.0));

        let card = theme.card_frame(10.0);
        assert_eq!(card.fill, theme.card);
        assert_eq!(card.stroke, Stroke::NONE);
        assert_eq!(card.rounding, Rounding::same(10.0));

        let badge = theme.badge_frame(theme.card, theme.accent_warm);
        assert_eq!(badge.fill, theme.card);
        assert_eq!(badge.stroke.color, theme.accent_warm);

        let panel = theme.panel_frame();
        assert_eq!(panel.fill, theme.bg);
        assert_eq!(panel.rounding, Rounding::same(12.0));
        assert_eq!(panel.stroke, Stroke::new(1.0_f32, theme.border));

        let panel_max = theme.panel_frame_with_state(false);
        assert_eq!(panel_max.fill, theme.bg);
        assert_eq!(panel_max.rounding, Rounding::ZERO);
        assert_eq!(panel_max.stroke, Stroke::NONE);
    }

    #[test]
    fn test_custom_accent_override() {
        let custom = [100, 200, 250];
        let theme = Theme::from_name("Eclipse", Some(custom));
        assert_eq!(theme.accent, Color32::from_rgb(100, 200, 250));
        assert_eq!(theme.accent_glow, Color32::from_rgba_premultiplied(100, 200, 250, 25));
    }

    #[test]
    fn test_theme_bento_palette() {
        let theme = Theme::from_name("Eclipse", None);
        let palette = theme.bento_palette();
        assert_eq!(palette.bg_bar, Color32::from_rgb(18, 21, 26));
        assert_eq!(palette.accent, theme.accent);
    }

    #[test]
    fn test_builtin_presets_and_crimson_terminal_tokens() {
        let presets = Theme::builtin_presets();
        assert_eq!(presets.len(), 6);
        assert_eq!(presets[0].name, "Eclipse Dark");
        assert_eq!(presets[1].name, "Crimson Terminal");
        assert_eq!(presets[2].name, "Slate Blue Terminal");
        assert_eq!(presets[3].name, "Obsidian Mono");
        assert_eq!(presets[4].name, "Gruvbox Warm");
        assert_eq!(presets[5].name, "Nord Frost");

        let slate = &presets[2];
        assert!(slate.supports_cli_mode);
        assert_eq!(slate.accent, Color32::from_rgb(90, 127, 163));
        assert_eq!(slate.bg_player_bar, Color32::from_rgb(20, 23, 27));
        assert_eq!(slate.lyric_active, Color32::from_rgb(111, 163, 216));

        let crimson = &presets[1];
        assert!(crimson.supports_cli_mode);
        assert!(crimson.use_monospace_ui);
        assert_eq!(crimson.card_rounding, 0.0);
        assert_eq!(crimson.button_rounding, 1.0);
        assert_eq!(crimson.frame_border_width, 1.0);
        assert_eq!(crimson.bg_player_bar, Color32::from_rgb(78, 32, 34));
        assert_eq!(crimson.bg_canvas, Color32::BLACK);
        assert_eq!(crimson.accent, Color32::from_rgb(229, 181, 82));
        assert_eq!(crimson.chip_active_bg, Color32::from_rgb(242, 236, 228));
        assert_eq!(crimson.chip_active_fg, Color32::BLACK);

        // Curated presets preserve their own accent even when cfg has an accent override
        let resolved = Theme::resolve_theme("crimson", Some([179, 136, 255]), &[]);
        assert_eq!(resolved.name, "Crimson Terminal");
        assert_eq!(resolved.accent, Color32::from_rgb(229, 181, 82));
    }

    #[test]
    fn test_toml_theme_loading_partial_and_malformed_recovery() {
        let dir = tempfile::TempDir::new().expect("create temp theme dir");

        // 1. Full valid TOML
        fs::write(
            dir.path().join("midnight_plum.toml"),
            r##"
name = "Midnight Plum"
bg_canvas = "#0F0A14"
bg_sidebar = "#0A070E"
bg_player_bar = "#1C1226"
accent = "#D8B4FE"
card_rounding = 2.0
use_monospace_ui = true
"##,
        )
        .unwrap();

        // 2. Partial override without explicit name -> falls back to file stem + Eclipse Dark defaults
        fs::write(
            dir.path().join("solar_amber.toml"),
            r##"
accent = "#F59E0B"
"##,
        )
        .unwrap();

        // 3. Malformed TOML -> skipped gracefully without crashing
        fs::write(dir.path().join("broken.toml"), "accent = \"not-a-hex\"\n[[[").unwrap();

        let loaded = Theme::load_custom_themes_from_dir(dir.path());
        assert_eq!(loaded.len(), 2);

        let plum = loaded.iter().find(|t| t.name == "Midnight Plum").unwrap();
        assert_eq!(plum.bg_canvas, Color32::from_rgb(15, 10, 20));
        assert_eq!(plum.bg_player_bar, Color32::from_rgb(28, 18, 38));
        assert_eq!(plum.accent, Color32::from_rgb(216, 180, 254));
        assert!(plum.use_monospace_ui);

        let solar = loaded.iter().find(|t| t.name == "solar_amber").unwrap();
        assert_eq!(solar.accent, Color32::from_rgb(245, 158, 11));
        assert_eq!(solar.bg_canvas, Theme::default().bg_canvas);
    }

    #[test]
    fn test_apply_color_overrides_none_preserves_and_some_updates() {
        let mut theme = Theme::crimson_terminal();
        let baseline = theme.clone();
        theme.apply_color_overrides(
            &crate::config::TerminalColorOverrides::default(),
            &crate::config::LyricsColorOverrides::default(),
        );
        assert_eq!(theme, baseline);

        let term_ovr = crate::config::TerminalColorOverrides {
            canvas_bg: Some([10, 20, 30]),
            player_bar_bg: Some([40, 15, 20]),
            accent: Some([120, 200, 255]),
            border: Some([90, 90, 90]),
            text_primary: Some([250, 250, 250]),
        };
        let lyr_ovr = crate::config::LyricsColorOverrides {
            active_color: Some([255, 255, 255]),
            upcoming_color: Some([150, 150, 160]),
            inactive_color: Some([100, 100, 110]),
        };
        theme.apply_color_overrides(&term_ovr, &lyr_ovr);
        assert_eq!(theme.bg_cli_canvas, Color32::from_rgb(10, 20, 30));
        assert_eq!(theme.bg_player_bar, Color32::from_rgb(40, 15, 20));
        assert_eq!(theme.accent, Color32::from_rgb(120, 200, 255));
        assert_eq!(theme.border_frame, Color32::from_rgb(90, 90, 90));
        assert_eq!(theme.text_primary, Color32::from_rgb(250, 250, 250));
        assert_eq!(theme.lyric_active, Color32::from_rgb(255, 255, 255));
        assert_eq!(theme.lyric_upcoming, Some(Color32::from_rgb(150, 150, 160)));
        assert_eq!(theme.lyric_near, Color32::from_rgb(100, 100, 110));
    }

    #[test]
    fn test_contrast_text_for_dark_and_light_backgrounds() {
        let light = Color32::from_rgb(244, 244, 246);
        let dark = Color32::from_rgb(17, 17, 20);
        // Dark crimson (#7A1F1F) & slate blue (#4D6E91) -> crisp off-white
        assert_eq!(contrast_text_for(Color32::from_rgb(0x7A, 0x1F, 0x1F)), light);
        assert_eq!(contrast_text_for(Color32::from_rgb(0x4D, 0x6E, 0x91)), light);
        // Warm gold (#E5B552) & cream (#F2ECE4) -> near-black
        assert_eq!(contrast_text_for(Color32::from_rgb(0xE5, 0xB5, 0x52)), dark);
        assert_eq!(contrast_text_for(Color32::from_rgb(0xF2, 0xEC, 0xE4)), dark);
    }

    #[test]
    fn test_parse_hex_color_rejects_non_ascii_without_panic() {
        // 6 UTF-8 bytes ("日本") and 8 UTF-8 bytes ("あいう" / emoji) must return Err, never panic.
        assert!(Theme::parse_hex_rgb("日本").is_err());
        assert!(Theme::parse_hex_rgb("#日本").is_err());
        assert!(hex_color::parse_hex_color("日本").is_err());
        assert!(hex_color::parse_hex_color("#\u{1F600}\u{1F600}").is_err());
        assert_eq!(Theme::parse_hex_rgb("#7A1F1F").unwrap(), [0x7A, 0x1F, 0x1F]);
    }

    #[test]
    fn test_readable_accent_fg_lifts_low_contrast_custom_accents() {
        let black = Color32::from_rgb(0, 0, 0);
        let light = Color32::from_rgb(244, 244, 246);
        let dark = Color32::from_rgb(17, 17, 20);
        assert_eq!(readable_accent_fg(Color32::from_rgb(0x0A, 0x0A, 0x0A), black), light);
        assert_eq!(readable_accent_fg(Color32::from_rgb(0x7A, 0x1F, 0x1F), black), light);
        assert_eq!(readable_accent_fg(Color32::from_rgb(0xB3, 0x88, 0xFF), black), Color32::from_rgb(0xB3, 0x88, 0xFF));
        assert_eq!(readable_accent_fg(Color32::WHITE, Color32::from_rgb(0xF2, 0xEC, 0xE4)), dark);
    }
}
