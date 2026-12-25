//! Theme-aware Subtle ASCII visual overlay engine.
//!
//! Pure `egui` + `std` implementation:
//! - Semantic [`AsciiPalette`] derived strictly from the active [`Theme`] tokens
//!   (dark, light, tinted, flat/OLED, and adaptive cover-art themes).
//! - White-alpha mask textures uploaded once and GPU-tinted per frame so theme
//!   switches never re-upload textures.
//! - Pixel-snapped dot-matrix rendering for the real-FFT spectrum and cached
//!   `Arc<egui::Galley>` rendering for the bottom player bar erosion seam.

use std::sync::Arc;
use std::time::Duration;

use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Align2, Color32, ColorImage, Context, FontFamily, FontId, Galley, Painter, Pos2,
    Rect, Stroke, TextFormat, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode, Ui,
};

use crate::config::AsciiStyle;
use crate::ui::bento_theme::BentoPalette;
use crate::ui::theme::{contrast_text_for, Theme};

/// Strict ASCII glyph set for the sparse stepped seam divider.
const SEAM_GLYPHS: [char; 6] = ['.', ':', '-', '=', '+', '*'];

/// Tile size in logical pixels for the repeating dot grid mask.
pub const DOT_GRID_TILE_PX: usize = 16;

/// Occulting disc radius as a fraction of the half-width of the corona texture.
const CORONA_DISC_NORM_RADIUS: f32 = 0.42;

/// Minimum perceptual luminance separation between `main_bg` and `player_bar_bg`
/// before substituting a raised/blended seam bottom tone (guards flat & OLED themes).
const FLAT_SEAM_LUM_EPSILON: f32 = 0.03;

/// Minimum perceptual luminance separation between `spectrum_body` and `card_bg`.
const MIN_SPECTRUM_LUM_DELTA: f32 = 0.24;

/// Repaint interval (ms) for active Home / Now Playing dot-matrix spectrum updates (~20 fps).
pub const SPECTRUM_STEP_MS: u64 = 48;

/// Repaint interval (ms) while the Home eclipse corona is actively hovered or decaying (~15 fps).
pub const ECLIPSE_ACTIVE_STEP_MS: u64 = 66;

/// Repaint interval (ms) for calm idle seam divider & eclipse shimmer stepping (~8.3 fps).
pub const SEAM_STEP_MS: u64 = 120;

/// Minimum interval (s) between corona texture re-evaluations while playing, hovered, or decaying.
const ECLIPSE_ACTIVE_UPLOAD_STEP_SEC: f64 = 0.060;

/// Minimum interval (s) between corona texture re-evaluations while calm and idle.
const ECLIPSE_IDLE_UPLOAD_STEP_SEC: f64 = 0.100;

/// Mid-tone white-alpha level for 3-tone Bayer dithering (matches Eclipse-Web's ~44% mid tone).
const CORONA_MID_ALPHA: u8 = 118;

const ASCII_STYLE_CTX_KEY: &str = "eclipse_ascii_active_style";
const ASCII_DETAIL_SEAM_CTX_KEY: &str = "eclipse_ascii_detail_seam_cache";
const ASCII_MINI_METER_CTX_KEY: &str = "eclipse_ascii_mini_meter_state";
const ASCII_MINI_METER_VISIBLE_CTX_KEY: &str = "eclipse_ascii_mini_meter_visible";

/// Stores the active [`AsciiStyle`] in `egui`'s per-frame temp memory for read-only
/// access across views without threading boilerplate flags through every signature.
pub fn set_active_style(ctx: &Context, style: AsciiStyle) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(ASCII_STYLE_CTX_KEY), style));
}

/// Reads the active [`AsciiStyle`] from `egui`'s temp memory (defaults to `AsciiStyle::Off`).
pub fn active_style(ctx: &Context) -> AsciiStyle {
    ctx.data(|d| {
        d.get_temp::<AsciiStyle>(egui::Id::new(ASCII_STYLE_CTX_KEY))
            .unwrap_or(AsciiStyle::Off)
    })
}

/// Resets per-frame active-row mini meter visibility and seeds context state from `AsciiCache`.
pub fn begin_frame_mini_meter(ctx: &Context, state: &AsciiMiniMeterState) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new(ASCII_MINI_METER_VISIBLE_CTX_KEY), false);
        d.insert_temp(egui::Id::new(ASCII_MINI_METER_CTX_KEY), state.clone());
    });
}

/// Syncs the mini meter state back into `AsciiCache` after UI rendering and returns
/// whether an active-row mini meter was rendered inside the visible viewport this frame.
pub fn end_frame_mini_meter(ctx: &Context, state: &mut AsciiMiniMeterState) -> bool {
    ctx.data(|d| {
        if let Some(updated) = d.get_temp::<AsciiMiniMeterState>(egui::Id::new(ASCII_MINI_METER_CTX_KEY)) {
            *state = updated;
        }
        d.get_temp::<bool>(egui::Id::new(ASCII_MINI_METER_VISIBLE_CTX_KEY))
            .unwrap_or(false)
    })
}

/// Deterministic 8x8 Bayer ordered-dither threshold matrix.
const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

// =============================================================================
// 1. Semantic Palette & O(1) Theme Cache Key
// =============================================================================

/// Semantic color tokens for all Subtle ASCII overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiPalette {
    pub corona: Color32,
    pub disc: Color32,
    pub reticle: Color32,
    pub dot_grid: Color32,
    pub index_prefix: Color32,
    pub spectrum_body: Color32,
    pub spectrum_peak: Color32,
    pub spectrum_idle: Color32,
    pub bracket: Color32,
    pub seam_top: Color32,
    pub seam_bottom: Color32,
    pub seam_glyph: Color32,
}

/// Lightweight RGBA snapshot used to invalidate cached `Galley`s in O(1)
/// on theme or accent changes without re-uploading GPU mask textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AsciiThemeKey {
    pub main_bg: [u8; 4],
    pub banner_bg: [u8; 4],
    pub card_bg: [u8; 4],
    pub player_bar_bg: [u8; 4],
    pub surface_raised: [u8; 4],
    pub text_primary: [u8; 4],
    pub text_muted: [u8; 4],
    pub border_subtle: [u8; 4],
    pub accent: [u8; 4],
}

impl AsciiThemeKey {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            main_bg: theme.bg_canvas.to_array(),
            banner_bg: theme.bg_canvas.to_array(),
            card_bg: theme.bg_surface.to_array(),
            player_bar_bg: theme.bg_player_bar.to_array(),
            surface_raised: theme.surface_hover.to_array(),
            text_primary: theme.text_primary.to_array(),
            text_muted: theme.text_muted.to_array(),
            border_subtle: theme.border_frame.to_array(),
            accent: theme.accent.to_array(),
        }
    }
}

/// Normalized perceived luminance in `0.0..=1.0` matching `theme::contrast_text_for`.
#[inline]
pub fn perceived_luminance(c: Color32) -> f32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0
}

#[inline]
fn opaque_rgb(c: Color32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

#[inline]
fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

#[inline]
fn blend_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let [ar, ag, ab, _] = a.to_srgba_unmultiplied();
    let [br, bg, bb, _] = b.to_srgba_unmultiplied();
    let lerp = |x: u8, y: u8| -> u8 {
        ((x as f32 + (y as f32 - x as f32) * t).round() as i32).clamp(0, 255) as u8
    };
    Color32::from_rgb(lerp(ar, br), lerp(ag, bg), lerp(ab, bb))
}

/// Blends `fg` toward `fallback` just enough to achieve `min_delta` perceived
/// luminance separation against `bg`, preserving accent hue whenever possible.
fn ensure_min_lum_delta(fg: Color32, bg: Color32, fallback: Color32, min_delta: f32) -> Color32 {
    let bg_lum = perceived_luminance(bg);
    if (perceived_luminance(fg) - bg_lum).abs() >= min_delta {
        return opaque_rgb(fg);
    }
    for step in 1..=20 {
        let candidate = blend_rgb(fg, fallback, step as f32 / 20.0);
        if (perceived_luminance(candidate) - bg_lum).abs() >= min_delta {
            return candidate;
        }
    }
    opaque_rgb(fallback)
}

impl AsciiPalette {
    /// Derives every ASCII overlay color strictly from the active theme's semantic tokens.
    pub fn from_theme(theme: &Theme) -> Self {
        Self::from_tokens(
            theme.bg_canvas,
            theme.bg_surface,
            theme.bg_player_bar,
            theme.surface_hover,
            theme.text_primary,
            theme.text_muted,
            theme.border_frame,
            theme.accent,
        )
    }

    /// Derives every ASCII overlay color from an active [`BentoPalette`] when `&Theme` is not in scope.
    pub fn from_bento_palette(palette: &BentoPalette) -> Self {
        Self::from_tokens(
            palette.bg_center,
            palette.bg_card,
            palette.bg_player_bar,
            palette.bg_card_hover,
            palette.text_primary,
            palette.text_muted,
            palette.seam,
            palette.accent,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_tokens(
        main_bg: Color32,
        card_bg: Color32,
        player_bar_bg: Color32,
        surface_raised: Color32,
        text_primary: Color32,
        text_muted: Color32,
        border_subtle: Color32,
        accent: Color32,
    ) -> Self {
        let main_bg = opaque_rgb(main_bg);
        let banner_bg = main_bg;
        let card_bg = opaque_rgb(card_bg);
        let player_bar_bg = opaque_rgb(player_bar_bg);
        let surface_raised = opaque_rgb(surface_raised);
        let text_primary = opaque_rgb(text_primary);
        let text_muted = opaque_rgb(text_muted);
        let border_subtle = opaque_rgb(border_subtle);
        let accent = opaque_rgb(accent);
        let is_dark = perceived_luminance(main_bg) < 0.5;

        // Polarity-aware corona, reticle, dot grid, brackets, and seam glyphs
        let (corona, reticle, dot_grid, bracket, seam_glyph) = if is_dark {
            let corona_base = blend_rgb(text_primary, accent, 0.16);
            let reticle_base =
                if (perceived_luminance(border_subtle) - perceived_luminance(main_bg)).abs() >= 0.04
                {
                    blend_rgb(border_subtle, text_muted, 0.45)
                } else {
                    text_muted
                };
            (
                with_alpha(corona_base, 138),                     // ~54% alpha
                with_alpha(reticle_base, 26),                     // ~10% alpha
                with_alpha(text_muted, 16),                       // ~6.3% alpha across full canvas
                with_alpha(text_primary, 82),                     // ~32% alpha crisp on adaptive gradients
                with_alpha(text_muted, 112),                      // ~44% alpha
            )
        } else {
            // Light theme: crisp dark-ink halftone print polarity
            (
                with_alpha(text_primary, 84),                     // ~33% alpha
                with_alpha(text_muted, 38),                       // ~15% alpha
                with_alpha(text_muted, 24),                       // ~9.4% alpha across full canvas
                with_alpha(text_primary, 70),                     // ~27% alpha dark ink
                with_alpha(text_primary, 108),                    // ~42% alpha dark ink
            )
        };

        // Flat / OLED seam guard: ensure stepped erosion remains legible even when
        // main_bg == player_bar_bg (including pure #000000 OLED themes).
        let seam_top = main_bg;
        let seam_bottom = if (perceived_luminance(main_bg) - perceived_luminance(player_bar_bg))
            .abs()
            < FLAT_SEAM_LUM_EPSILON
        {
            if (perceived_luminance(surface_raised) - perceived_luminance(main_bg)).abs()
                >= FLAT_SEAM_LUM_EPSILON
            {
                surface_raised
            } else {
                let lift_target = if (perceived_luminance(text_muted)
                    - perceived_luminance(main_bg))
                .abs()
                    >= 0.10
                {
                    text_muted
                } else {
                    contrast_text_for(main_bg)
                };
                blend_rgb(main_bg, lift_target, 0.10)
            }
        } else {
            player_bar_bg
        };

        // Adaptive accent contrast guard against card_bg
        let contrast_target =
            if (perceived_luminance(text_primary) - perceived_luminance(card_bg)).abs()
                >= MIN_SPECTRUM_LUM_DELTA
            {
                text_primary
            } else {
                contrast_text_for(card_bg)
            };
        let safe_spectrum =
            ensure_min_lum_delta(accent, card_bg, contrast_target, MIN_SPECTRUM_LUM_DELTA);
        let safe_prefix = ensure_min_lum_delta(accent, card_bg, contrast_target, 0.24);

        Self {
            corona,
            disc: banner_bg,
            reticle,
            dot_grid,
            index_prefix: with_alpha(safe_prefix, 210),
            spectrum_body: with_alpha(safe_spectrum, 232),
            spectrum_peak: text_primary,
            spectrum_idle: with_alpha(text_muted, 46), // ~18% alpha pinpoint baseline
            bracket,
            seam_top,
            seam_bottom,
            seam_glyph,
        }
    }

    /// Applies a restrained active-track cover-art accent tint to `spectrum_body`
    /// (55% cover accent + 45% theme `text_primary`), still contrast-guarded against `card_bg`.
    pub fn with_cover_accent(mut self, cover_accent: Option<Color32>, theme: &Theme) -> Self {
        if let Some(cover) = cover_accent {
            let card_bg = opaque_rgb(theme.bg_surface);
            let text_primary = opaque_rgb(theme.text_primary);
            let contrast_target =
                if (perceived_luminance(text_primary) - perceived_luminance(card_bg)).abs()
                    >= MIN_SPECTRUM_LUM_DELTA
                {
                    text_primary
                } else {
                    contrast_text_for(card_bg)
                };
            let blended = blend_rgb(text_primary, opaque_rgb(cover), 0.55);
            let safe =
                ensure_min_lum_delta(blended, card_bg, contrast_target, MIN_SPECTRUM_LUM_DELTA);
            self.spectrum_body = with_alpha(safe, 232);
        }
        self
    }
}

// =============================================================================
// 2. White-Alpha Mask Generation & GPU / Galley Cache
// =============================================================================

/// Generates a repeating `16x16` white-alpha dot-grid tile mask.
/// Every pixel is strictly `(255, 255, 255, 255)` or `alpha == 0`.
pub fn generate_dot_grid_image() -> ColorImage {
    let mut pixels = vec![Color32::from_white_alpha(0); DOT_GRID_TILE_PX * DOT_GRID_TILE_PX];
    let center = DOT_GRID_TILE_PX / 2;
    pixels[center * DOT_GRID_TILE_PX + center] = Color32::from_white_alpha(255);
    ColorImage {
        size: [DOT_GRID_TILE_PX, DOT_GRID_TILE_PX],
        pixels,
    }
}

/// Precomputed per-pixel polar & harmonic basis for a single annulus cell of the live
/// axis-aligned Bayer-dithered solar corona. Interior occulting-disc pixels (`r < r_disc`)
/// and outer/corner pixels (`r >= 0.98`) are excluded so those stay permanently transparent.
#[derive(Clone, Copy)]
struct EclipseCell {
    idx: usize,
    dr: f32,
    dir_x: f32,
    dir_y: f32,
    h2: [f32; 2],
    h3: [f32; 2],
    h5: [f32; 2],
    h7: [f32; 2],
    ripple_sin: f32,
    ripple_cos: f32,
    limb: f32,
    flare_decay: f32,
    edge_taper: f32,
    bayer: f32,
}

fn corona_texture_options() -> TextureOptions {
    TextureOptions {
        magnification: TextureFilter::Nearest,
        minification: TextureFilter::Nearest,
        wrap_mode: TextureWrapMode::ClampToEdge,
        ..Default::default()
    }
}

fn corona_bucket_size(desired_diameter: f32) -> usize {
    let d = if desired_diameter.is_finite() {
        desired_diameter
    } else {
        160.0
    };
    ((((d / 32.0).round() as i32) * 32).clamp(128, 192)) as usize
}

/// Builds the precomputed annulus cell field once per texture size bucket.
/// Harmonic and radial-ripple basis pairs eliminate per-pixel trig during live updates.
fn build_eclipse_field(size: usize) -> Vec<EclipseCell> {
    let size = size.max(16);
    let inv_size = 1.0 / size as f32;
    let mut cells = Vec::with_capacity((size * size * 2) / 3);

    for y in 0..size {
        let ny = ((y as f32 + 0.5) * inv_size) * 2.0 - 1.0;
        let bayer_row = BAYER_8X8[y & 7];
        for x in 0..size {
            let nx = ((x as f32 + 0.5) * inv_size) * 2.0 - 1.0;
            let r = (nx * nx + ny * ny).sqrt();
            if r < CORONA_DISC_NORM_RADIUS || r >= 0.98 {
                continue;
            }

            let inv_r = 1.0 / r;
            let dir_x = nx * inv_r;
            let dir_y = ny * inv_r;
            let dr = r / CORONA_DISC_NORM_RADIUS - 1.0;
            let theta = ny.atan2(nx);

            let (s2, c2) = (2.0 * theta).sin_cos();
            let (s3, c3) = (3.0 * theta).sin_cos();
            let (s5, c5) = (5.0 * theta).sin_cos();
            let (s7, c7) = (7.0 * theta).sin_cos();
            let (ripple_sin, ripple_cos) = (dr * 6.5).sin_cos();

            let taper = ((0.96 - r) / 0.22).clamp(0.0, 1.0);
            let edge_taper = taper * taper * (3.0 - 2.0 * taper);
            let limb = (-dr * 11.2).exp() * 0.92;
            let flare_decay = (-dr * 4.2).exp();
            let bayer = (bayer_row[x & 7] as f32 + 0.5) / 64.0;

            cells.push(EclipseCell {
                idx: y * size + x,
                dr,
                dir_x,
                dir_y,
                h2: [c2, s2],
                h3: [c3, s3],
                h5: [c5, s5],
                h7: [c7, s7],
                ripple_sin,
                ripple_cos,
                limb,
                flare_decay,
                edge_taper,
                bayer,
            });
        }
    }

    cells
}

/// Evaluates the live axis-aligned 3-tone Bayer-dithered solar corona in-place into `pixels`.
/// Writes strictly `Color32::from_white_alpha(alpha)` or `Color32::TRANSPARENT`.
fn evaluate_eclipse_corona(
    cells: &[EclipseCell],
    pixels: &mut [Color32],
    time_sec: f64,
    bass: f32,
    cursor_dir: [f32; 2],
    cursor_strength: f32,
) {
    use std::f64::consts::TAU;

    let t = if time_sec.is_finite() { time_sec } else { 0.0 };
    let b = if bass.is_finite() {
        bass.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let flare_strength = if cursor_strength.is_finite() {
        cursor_strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let has_flare = flare_strength > 0.0
        && cursor_dir[0].is_finite()
        && cursor_dir[1].is_finite()
        && (cursor_dir[0] * cursor_dir[0] + cursor_dir[1] * cursor_dir[1]) > 1e-4;

    // Wrap every phase in f64 before casting to f32 (long-uptime precision safety).
    // Harmonic angular speeds match Eclipse-Web (phase rate 0.90 rad/s * [0.45, -0.62, 0.34, -0.25]).
    let (s1, c1) = ((t * 0.405 + 0.2925).rem_euclid(TAU) as f32).sin_cos();
    let (s2, c2) = ((-t * 0.558 + 0.697).rem_euclid(TAU) as f32).sin_cos();
    let (s3, c3) = ((t * 0.306 - 0.479).rem_euclid(TAU) as f32).sin_cos();
    let (s4, c4) = ((-t * 0.225 + 2.1375).rem_euclid(TAU) as f32).sin_cos();
    let (sr, cr) = ((t * 1.65).rem_euclid(TAU) as f32).sin_cos();
    let breath = 0.5 + 0.5 * ((t * 0.65).rem_euclid(TAU) as f32).sin();

    let reach = 1.0 + 0.05 * breath + 0.22 * b;
    let bass_boost = 1.0 + 0.10 * b;
    let flare_gain = 0.48 * flare_strength;

    for cell in cells {
        // cos(n*a + p) = cos(n*a)*cos(p) - sin(n*a)*sin(p) (zero per-pixel trig)
        let h2 = cell.h2[0] * c1 - cell.h2[1] * s1;
        let h3 = cell.h3[0] * c2 - cell.h3[1] * s2;
        let h5 = cell.h5[0] * c3 - cell.h5[1] * s3;
        let h7 = cell.h7[0] * c4 - cell.h7[1] * s4;
        let harmonic = 0.62 + 0.34 * h2 + 0.26 * h3 + 0.17 * h5 + 0.09 * h7;
        let safe_mod = harmonic.max(0.22);

        // Subtle outward-traveling radial plasma ripple: sin(k*dr - w*t)
        let ripple = 1.0 + 0.075 * (cell.ripple_sin * cr - cell.ripple_cos * sr);

        let corona = (-cell.dr * (2.95 / (safe_mod * reach))).exp()
            * (0.44 + 0.30 * safe_mod)
            * ripple
            * bass_boost;

        // Directional cursor diamond-ring flare: cosAlign^7 * exp(-dr * 4.2)
        let flare = if has_flare {
            let align = (cell.dir_x * cursor_dir[0] + cell.dir_y * cursor_dir[1]).max(0.0);
            if align > 0.0 {
                let a2 = align * align;
                let a6 = a2 * a2 * a2;
                a6 * align * cell.flare_decay * flare_gain
            } else {
                0.0
            }
        } else {
            0.0
        };

        let intensity = ((cell.limb + corona + flare) * cell.edge_taper).clamp(0.0, 1.0);
        let scaled = intensity * 2.0;
        let alpha = if scaled > 1.0 {
            if scaled - 1.0 > cell.bayer {
                255
            } else {
                CORONA_MID_ALPHA
            }
        } else if scaled > cell.bayer {
            CORONA_MID_ALPHA
        } else {
            0
        };

        pixels[cell.idx] = if alpha == 0 {
            Color32::TRANSPARENT
        } else {
            Color32::from_white_alpha(alpha)
        };
    }
}

/// Persistent zero-allocation state for the Home / Now Playing dot-matrix spectrum.
#[derive(Default)]
pub struct AsciiSpectrumState {
    smoothed: Vec<f32>,
    peaks: Vec<f32>,
    peak_hold_ticks: Vec<u8>,
    raw_scratch: Vec<f32>,
    spatial_scratch: Vec<f32>,
    last_tick: u64,
    initialized: bool,
}

impl AsciiSpectrumState {
    /// Returns `true` while any smoothed column or floating peak is still decaying back to zero.
    pub fn is_decaying(&self) -> bool {
        self.smoothed.iter().any(|&v| v > 0.0) || self.peaks.iter().any(|&v| v > 0.0)
    }
}

const MAX_SEAM_CACHE_SLOTS: usize = 4;

#[derive(Clone)]
struct SeamCacheSlot {
    cols: usize,
    last_tick: u64,
    last_theme_key: AsciiThemeKey,
    // -1: seam_bottom steps into top half; +1: seam_top steps into bottom half; 0: flat
    step_dirs: Vec<i8>,
    galley: Option<Arc<Galley>>,
}

/// Multi-width cached stepped seam cells & glyph `Galley` so the full-width bottom
/// player bar and narrower detail-view headers never evict each other within a frame.
#[derive(Default, Clone)]
pub struct AsciiSeamCache {
    slots: Vec<SeamCacheSlot>,
}

impl AsciiSeamCache {
    /// Returns how many distinct width buckets are currently retained in cache.
    pub fn cached_width_count(&self) -> usize {
        self.slots.len()
    }
}

/// Persistent zero-allocation state for the 3-column active-row mini equalizer.
#[derive(Default, Clone)]
pub struct AsciiMiniMeterState {
    levels: [f32; 3],
    last_tick: u64,
    initialized: bool,
}

impl AsciiMiniMeterState {
    /// Returns `true` while any of the 3 smoothed bands is still decaying back to zero.
    pub fn is_decaying(&self) -> bool {
        self.levels.iter().any(|&v| v > 0.0)
    }

    /// Returns the current 3 smoothed band levels in `0.0..=1.0`.
    pub fn levels(&self) -> [f32; 3] {
        self.levels
    }
}

/// Top-level UI cache holding white-alpha GPU textures and reusable ASCII galley caches.
/// Stored on `EclipseApp`; never re-uploads textures when switching themes.
#[derive(Default)]
pub struct AsciiCache {
    dot_grid_tex: Option<TextureHandle>,
    corona_tex: Option<(u32, TextureHandle)>,
    corona_bucket: usize,
    corona_field: Vec<EclipseCell>,
    corona_image: Option<ColorImage>,
    last_upload_time: Option<f64>,
    upload_count: u64,
    pub spectrum: AsciiSpectrumState,
    pub mini_meter: AsciiMiniMeterState,
    pub seam: AsciiSeamCache,
    eclipse_bass: f32,
    eclipse_last_time: Option<f64>,
    cursor_dir: [f32; 2],
    cursor_strength: f32,
    cursor_last_time: Option<f64>,
}

impl AsciiCache {
    /// Returns `true` while the 3-column active-row mini meter is still decaying to idle.
    pub fn is_mini_meter_decaying(&self) -> bool {
        self.mini_meter.is_decaying()
    }

    /// Returns `true` while the eclipse corona bass pulse is still decaying back to `0.0`.
    pub fn is_eclipse_decaying(&self) -> bool {
        self.eclipse_bass >= 0.002
    }

    /// Returns `true` while the eclipse bass pulse or cursor hover flare is active/settling.
    pub fn is_eclipse_active(&self) -> bool {
        self.is_eclipse_decaying() || self.cursor_strength >= 0.002
    }

    /// Updates the frame-rate-independent smoothed bass energy (`0.0..=1.0`) from real FFT `bands`.
    /// Never synthesizes waves; decays cleanly to `0.0` when paused or when `bands` is empty.
    pub fn update_eclipse_bass(&mut self, time_sec: f64, bands: &[f32], is_playing: bool) -> f32 {
        if !time_sec.is_finite() {
            return self.eclipse_bass;
        }
        let dt = self
            .eclipse_last_time
            .map_or(0.0, |prev| (time_sec - prev).clamp(0.0, 0.25)) as f32;
        self.eclipse_last_time = Some(time_sec);
        if dt == 0.0 {
            return self.eclipse_bass;
        }

        let target = if is_playing && !bands.is_empty() {
            let low_len = (bands.len() / 5).max(1);
            let mut sum = 0.0_f32;
            for &v in &bands[..low_len] {
                sum += sanitize_band(v);
            }
            let avg = sum / low_len as f32;
            ((avg - 0.06) / (1.0 - 0.06)).clamp(0.0, 1.0).powf(1.25)
        } else {
            0.0
        };

        let tau = if target > self.eclipse_bass {
            0.09_f32
        } else {
            0.38_f32
        };
        let k = 1.0 - (-dt / tau).exp();
        self.eclipse_bass = (self.eclipse_bass + (target - self.eclipse_bass) * k).clamp(0.0, 1.0);
        if target == 0.0 && self.eclipse_bass < 0.002 {
            self.eclipse_bass = 0.0;
        }
        self.eclipse_bass
    }

    /// Updates the `dt`-normalized cursor hover direction and strength (`0.0..=1.0`) relative to
    /// the eclipse center. Smoothly decays back to `0.0` when `hover_pos` is `None` or out of range.
    pub fn update_eclipse_cursor(
        &mut self,
        time_sec: f64,
        center: Pos2,
        corona_diameter: f32,
        hover_pos: Option<Pos2>,
    ) {
        if !time_sec.is_finite() || !center.x.is_finite() || !center.y.is_finite() {
            return;
        }
        let dt = self
            .cursor_last_time
            .map_or(0.0, |prev| (time_sec - prev).clamp(0.0, 0.25)) as f32;
        self.cursor_last_time = Some(time_sec);

        let diameter = if corona_diameter.is_finite() && corona_diameter > 0.0 {
            corona_diameter
        } else {
            160.0
        };
        let max_range = (diameter * 2.2).max(260.0);
        let inner_range = diameter * 0.5;

        let mut target_dir: Option<[f32; 2]> = None;
        let mut target_strength = 0.0_f32;

        if let Some(pos) = hover_pos.filter(|p| p.x.is_finite() && p.y.is_finite()) {
            let dx = pos.x - center.x;
            let dy = pos.y - center.y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 1.0 && dist <= max_range {
                target_dir = Some([dx / dist, dy / dist]);
                let prox = (1.0
                    - ((dist - inner_range).max(0.0) / (max_range - inner_range).max(1.0)))
                .clamp(0.0, 1.0);
                target_strength = prox * prox * (3.0 - 2.0 * prox);
            }
        }

        if let Some([nx, ny]) = target_dir {
            if self.cursor_strength < 0.002
                || (self.cursor_dir[0] * self.cursor_dir[0]
                    + self.cursor_dir[1] * self.cursor_dir[1])
                    < 1e-4
            {
                // Snap direction on fresh hover so the flare blooms directly toward the pointer.
                self.cursor_dir = [nx, ny];
            } else if dt > 0.0 {
                let dir_k = 1.0 - (-dt / 0.10_f32).exp();
                let vx = self.cursor_dir[0] + (nx - self.cursor_dir[0]) * dir_k;
                let vy = self.cursor_dir[1] + (ny - self.cursor_dir[1]) * dir_k;
                let len = (vx * vx + vy * vy).sqrt();
                if len > 1e-4 {
                    self.cursor_dir = [vx / len, vy / len];
                } else {
                    self.cursor_dir = [nx, ny];
                }
            }
        }

        if dt == 0.0 {
            return;
        }

        let tau = if target_strength > self.cursor_strength {
            0.11_f32
        } else {
            0.36_f32
        };
        let k = 1.0 - (-dt / tau).exp();
        self.cursor_strength =
            (self.cursor_strength + (target_strength - self.cursor_strength) * k).clamp(0.0, 1.0);
        if target_strength == 0.0 && self.cursor_strength < 0.002 {
            self.cursor_strength = 0.0;
        }
    }

    /// Rebuilds the precomputed annulus field on size-bucket changes and re-evaluates the
    /// persistent white-alpha `ColorImage` only when the stepped upload cadence has elapsed.
    /// Returns `true` when the CPU buffer was updated and needs a GPU upload.
    fn update_corona_image(
        &mut self,
        bucket: usize,
        time_sec: f64,
        bass: f32,
        is_active: bool,
    ) -> bool {
        let t = if time_sec.is_finite() { time_sec } else { 0.0 };
        let needs_rebuild = self.corona_bucket != bucket || self.corona_image.is_none();
        if needs_rebuild {
            self.corona_bucket = bucket;
            self.corona_field = build_eclipse_field(bucket);
            self.corona_image = Some(ColorImage::new([bucket, bucket], Color32::TRANSPARENT));
            self.last_upload_time = None;
        }

        let step_sec = if is_active {
            ECLIPSE_ACTIVE_UPLOAD_STEP_SEC
        } else {
            ECLIPSE_IDLE_UPLOAD_STEP_SEC
        };
        let should_eval = needs_rebuild
            || self
                .last_upload_time
                .is_none_or(|prev| (t - prev).abs() >= step_sec);

        if !should_eval {
            return false;
        }

        if let Some(image) = self.corona_image.as_mut() {
            evaluate_eclipse_corona(
                &self.corona_field,
                &mut image.pixels,
                t,
                bass,
                self.cursor_dir,
                self.cursor_strength,
            );
        }
        self.last_upload_time = Some(t);
        self.upload_count += 1;
        true
    }

    pub fn dot_grid_texture(&mut self, ctx: &Context) -> &TextureHandle {
        self.dot_grid_tex.get_or_insert_with(|| {
            let img = generate_dot_grid_image();
            let opts = TextureOptions {
                magnification: TextureFilter::Nearest,
                minification: TextureFilter::Nearest,
                wrap_mode: TextureWrapMode::Repeat,
                ..Default::default()
            };
            ctx.load_texture("ascii_dot_grid_mask", img, opts)
        })
    }

    /// Ensures the axis-aligned corona texture matches `desired_diameter` and performs a
    /// throttled `TextureHandle::set` update when the stepped cadence elapses.
    pub fn corona_texture(
        &mut self,
        ctx: &Context,
        desired_diameter: f32,
        time_sec: f64,
        bass: f32,
        is_active: bool,
    ) -> &TextureHandle {
        let bucket = corona_bucket_size(desired_diameter);
        let updated = self.update_corona_image(bucket, time_sec, bass, is_active);
        let bucket_u32 = bucket as u32;
        let needs_load = self
            .corona_tex
            .as_ref()
            .is_none_or(|(cached_bucket, _)| *cached_bucket != bucket_u32);

        if needs_load {
            let img = self
                .corona_image
                .as_ref()
                .expect("corona image initialized")
                .clone();
            let handle = ctx.load_texture("ascii_dithered_eclipse_mask", img, corona_texture_options());
            self.corona_tex = Some((bucket_u32, handle));
        } else if updated {
            let img = self
                .corona_image
                .as_ref()
                .expect("corona image initialized")
                .clone();
            if let Some((_, handle)) = self.corona_tex.as_mut() {
                handle.set(img, corona_texture_options());
            }
        }
        &self.corona_tex.as_ref().expect("corona texture initialized").1
    }
}

// =============================================================================
// 3. Repaint Scheduling Helper (Zero Tray/Minimized Spin)
// =============================================================================

/// Computes the stepped repaint interval for Subtle ASCII overlays, or `None`
/// when disabled or when the window is minimized / hidden to the tray.
///
/// - Live tabs (`Home`, `Now Playing`) OR a visible active-row mini meter while playing or
///   spectrum/meter decaying -> `48ms` (~20 fps).
/// - Visible on `Home` while paused & spectrum settled, if the eclipse cursor flare or bass
///   is active/decaying -> `66ms` (~15 fps).
/// - All other visible tabs (or paused & settled live tabs / scrolled-away meter) -> `120ms`.
pub fn ascii_repaint_interval(
    style: AsciiStyle,
    is_visible: bool,
    is_live_tab: bool,
    has_visible_active_meter: bool,
    is_playing: bool,
    is_decaying: bool,
    is_eclipse_active: bool,
) -> Option<Duration> {
    if style != AsciiStyle::Subtle || !is_visible {
        return None;
    }
    if (is_live_tab || has_visible_active_meter) && (is_playing || is_decaying) {
        Some(Duration::from_millis(SPECTRUM_STEP_MS))
    } else if is_eclipse_active {
        Some(Duration::from_millis(ECLIPSE_ACTIVE_STEP_MS))
    } else {
        Some(Duration::from_millis(SEAM_STEP_MS))
    }
}

// =============================================================================
// 4. Reusable Paint Helpers
// =============================================================================

/// Paints the tiled white-alpha `DotGrid` mask tinted with `palette.dot_grid`.
pub fn paint_dot_grid(
    painter: &Painter,
    rect: Rect,
    palette: &AsciiPalette,
    cache: &mut AsciiCache,
) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let tex_id = cache.dot_grid_texture(painter.ctx()).id();
    let tile = DOT_GRID_TILE_PX as f32;
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(rect.width() / tile, rect.height() / tile));
    painter
        .with_clip_rect(painter.clip_rect().intersect(rect))
        .image(tex_id, rect, uv, palette.dot_grid);
}

/// Paints faint stationary concentric hairline rings and subtle crosshair ticks centered at `center`.
/// Returns early if `radius` is non-positive or non-finite.
pub fn paint_polar_reticle(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    palette: &AsciiPalette,
    show_degree_tick: bool,
) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let reticle_stroke = Stroke::new(1.0_f32, palette.reticle);
    for mult in [1.38_f32, 1.88, 2.38] {
        painter.circle_stroke(center, radius * mult, reticle_stroke);
    }

    let inner_cross = radius * 1.08;
    let outer_cross = radius * 2.55;
    painter.line_segment(
        [
            pos2(center.x - outer_cross, center.y),
            pos2(center.x - inner_cross, center.y),
        ],
        reticle_stroke,
    );
    painter.line_segment(
        [
            pos2(center.x + inner_cross, center.y),
            pos2(center.x + outer_cross, center.y),
        ],
        reticle_stroke,
    );
    painter.line_segment(
        [
            pos2(center.x, center.y - outer_cross),
            pos2(center.x, center.y - inner_cross),
        ],
        reticle_stroke,
    );
    painter.line_segment(
        [
            pos2(center.x, center.y + inner_cross),
            pos2(center.x, center.y + outer_cross),
        ],
        reticle_stroke,
    );

    if show_degree_tick {
        let tick_pos = pos2(center.x - radius * 2.46, center.y - 4.0);
        painter.text(
            tick_pos,
            Align2::RIGHT_BOTTOM,
            "270\u{00B0}",
            FontId::new(9.5, FontFamily::Monospace),
            palette.reticle,
        );
    }
}

/// Draws a single crisp `1.0px` hairline circle slightly offset outward (`radius + 3.0`)
/// around circular avatars on hover or active state.
pub fn paint_hover_ring(painter: &Painter, center: Pos2, radius: f32, palette: &AsciiPalette) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    painter.circle_stroke(center, radius + 3.0, Stroke::new(1.0_f32, palette.bracket));
}

/// Paints the faint stationary polar reticle, axis-aligned live-morphing Bayer-dithered solar
/// corona, and steady occulting disc anchored to `anchor_rect` and clipped cleanly to `clip_rect`.
/// Throttles CPU re-evaluation and GPU texture updates to a stepped cadence.
#[allow(clippy::too_many_arguments)]
pub fn paint_dithered_eclipse(
    painter: &Painter,
    anchor_rect: Rect,
    clip_rect: Rect,
    palette: &AsciiPalette,
    cache: &mut AsciiCache,
    time_sec: f64,
    bands: &[f32],
    is_playing: bool,
    hover_pos: Option<Pos2>,
) {
    if anchor_rect.width() < 260.0 || anchor_rect.height() < 40.0 {
        return;
    }
    let clip = painter.clip_rect().intersect(clip_rect);
    if clip.width() <= 1.0 || clip.height() <= 1.0 {
        return;
    }
    let p = painter.with_clip_rect(clip);

    // Center in the open gap between the left greeting and right version badge, slightly biased right.
    let center_x = anchor_rect.left() + anchor_rect.width() * 0.58;
    let center_y = anchor_rect.center().y;
    let center = pos2(center_x, center_y);

    let corona_diameter = (anchor_rect.height() * 2.15).clamp(112.0, 196.0);
    let disc_r = corona_diameter * 0.5 * CORONA_DISC_NORM_RADIUS;

    let bass = cache.update_eclipse_bass(time_sec, bands, is_playing);
    cache.update_eclipse_cursor(time_sec, center, corona_diameter, hover_pos);
    let is_active = is_playing || cache.is_eclipse_active();

    // 1. Crisp stationary hairline polar reticle
    paint_polar_reticle(&p, center, disc_r, palette, anchor_rect.width() >= 560.0);

    // 2. Axis-aligned white-alpha Bayer corona mask tinted with palette.corona
    let tex_id = cache
        .corona_texture(painter.ctx(), corona_diameter, time_sec, bass, is_active)
        .id();
    let base_rect = Rect::from_center_size(center, vec2(corona_diameter, corona_diameter));
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let alpha_mul = (1.0 + 0.16 * bass).clamp(1.0, 1.16);
    let alpha = ((palette.corona.a() as f32) * alpha_mul)
        .round()
        .clamp(0.0, 220.0) as u8;
    let tint = with_alpha(palette.corona, alpha);
    p.image(tex_id, base_rect, uv, tint);

    // 3. Solid occulting disc centered cleanly over the reticle at its fixed radius
    p.circle_filled(center, disc_r, palette.disc);
}

/// Renders a standardized Subtle ASCII tab header with the tab title, optional
/// right-aligned monospace stat & controls, and a crisp `1.0px` horizontal bottom hairline rule.
pub fn paint_tab_header(
    ui: &mut Ui,
    title: &str,
    stat: Option<&str>,
    palette: &AsciiPalette,
    title_color: Color32,
    add_controls: impl FnOnce(&mut Ui),
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(title)
                    .size(22.0)
                    .color(title_color)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                add_controls(ui);
                if let Some(stat_str) = stat {
                    ui.label(
                        egui::RichText::new(stat_str)
                            .font(FontId::new(11.0, FontFamily::Monospace))
                            .color(palette.index_prefix),
                    );
                }
            });
        });
        ui.add_space(6.0);
        let (rule_rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rule_rect, egui::Rounding::ZERO, palette.reticle);
        ui.add_space(8.0);
    });
}

/// Renders a centered miniature faint polar reticle above a strict-ASCII `[ 00 // LABEL ]` line.
pub fn paint_ascii_empty_state(ui: &mut Ui, palette: &AsciiPalette, label: &str) {
    ui.vertical_centered(|ui| {
        let (reticle_rect, _) = ui.allocate_exact_size(vec2(124.0, 124.0), egui::Sense::hover());
        let p = ui
            .painter()
            .with_clip_rect(ui.clip_rect().intersect(reticle_rect));
        paint_polar_reticle(&p, reticle_rect.center(), 24.0, palette, false);
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(format!("[ 00 // {label} ]"))
                .font(FontId::new(12.0, FontFamily::Monospace))
                .color(palette.index_prefix)
                .strong(),
        );
    });
}

/// Renders an indexed section header such as `"01 // "` + tracked uppercase title.
pub fn paint_ascii_section_header(
    ui: &mut Ui,
    index: &str,
    title: &str,
    font_size: f32,
    title_color: Color32,
    palette: &AsciiPalette,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(
            egui::RichText::new(format!("{index} // "))
                .font(FontId::new(font_size, FontFamily::Monospace))
                .color(palette.index_prefix)
                .strong(),
        );
        ui.label(
            egui::RichText::new(title)
                .size(font_size)
                .color(title_color)
                .strong(),
        );
    });
}

/// Paints 4 crisp physical-pixel-snapped L-shaped corner brackets around `rect`
/// using the default `6.0pt` hero/detail cover breathing room (no connecting square box).
pub fn paint_corner_brackets(painter: &Painter, rect: Rect, palette: &AsciiPalette) {
    paint_corner_brackets_with_offset(painter, rect, palette, 6.0);
}

/// Paints 4 crisp physical-pixel-snapped L-shaped corner brackets around `rect`
/// expanded outward by `offset` points (e.g., `6.0` for hero/detail covers, `4.0` for compact grid cards).
pub fn paint_corner_brackets_with_offset(
    painter: &Painter,
    rect: Rect,
    palette: &AsciiPalette,
    offset: f32,
) {
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || !offset.is_finite()
        || offset < 0.0
        || rect.width() <= 8.0
        || rect.height() <= 8.0
    {
        return;
    }

    let ppp = painter.ctx().pixels_per_point().max(1.0);
    let px = 1.0 / ppp;
    let stroke_w = if ppp >= 1.75 { 2.0 * px } else { 1.0 * px };
    let half = stroke_w * 0.5;
    let snap_center = |v: f32| ((v * ppp).floor() + 0.5) * px;

    let outer = rect.expand(offset);
    let base_arm = if rect.width() < 120.0 { 6.0_f32 } else { 8.5_f32 };
    let arm = base_arm.min(rect.width() * 0.2).min(rect.height() * 0.2);
    let stroke = Stroke::new(stroke_w, palette.bracket);

    let x0 = snap_center(outer.left());
    let x1 = snap_center(outer.right());
    let y0 = snap_center(outer.top());
    let y1 = snap_center(outer.bottom());

    // Top-left
    painter.line_segment(
        [pos2(x0 - half, y0), pos2(snap_center(outer.left() + arm), y0)],
        stroke,
    );
    painter.line_segment(
        [pos2(x0, y0 - half), pos2(x0, snap_center(outer.top() + arm))],
        stroke,
    );
    // Top-right
    painter.line_segment(
        [pos2(x1 + half, y0), pos2(snap_center(outer.right() - arm), y0)],
        stroke,
    );
    painter.line_segment(
        [pos2(x1, y0 - half), pos2(x1, snap_center(outer.top() + arm))],
        stroke,
    );
    // Bottom-left
    painter.line_segment(
        [pos2(x0 - half, y1), pos2(snap_center(outer.left() + arm), y1)],
        stroke,
    );
    painter.line_segment(
        [pos2(x0, y1 + half), pos2(x0, snap_center(outer.bottom() - arm))],
        stroke,
    );
    // Bottom-right
    painter.line_segment(
        [pos2(x1 + half, y1), pos2(snap_center(outer.right() - arm), y1)],
        stroke,
    );
    painter.line_segment(
        [pos2(x1, y1 + half), pos2(x1, snap_center(outer.bottom() - arm))],
        stroke,
    );
}

/// Zero-pads 1-based track indices to at least 3 digits (`001`..`999`), expanding to
/// 4+ digits (`0001`..`1200`) only when `total >= 1000` so columns never shift mid-list.
pub fn format_track_index(one_based: usize, total: usize) -> String {
    let width = if total >= 1000 {
        total.to_string().len()
    } else {
        3
    };
    format!("{one_based:0width$}")
}

/// Aggregates real FFT `bands` into 3 contiguous frequency bands (low ~0..25%,
/// mid ~25..65%, high ~65..100%) and applies asymmetric attack/release smoothing.
/// Advances at most once per `tick` and decays cleanly to `[0.0; 3]` when paused or empty.
pub fn update_mini_meter_bands(
    state: &mut AsciiMiniMeterState,
    bands: &[f32],
    is_playing: bool,
    tick: u64,
) {
    let steps = if !state.initialized {
        state.initialized = true;
        state.last_tick = tick;
        1usize
    } else if tick > state.last_tick {
        let delta = (tick - state.last_tick).min(6) as usize;
        state.last_tick = tick;
        delta
    } else {
        0usize
    };

    if steps == 0 {
        return;
    }

    let targets: [f32; 3] = if is_playing && !bands.is_empty() {
        let n = bands.len();
        let low_end = (n / 4).max(1);
        let mid_start = low_end.min(n - 1);
        let mid_end = ((n * 65) / 100).max(mid_start + 1).min(n);
        let high_start = mid_end.min(n - 1);

        let avg_range = |start: usize, end: usize| -> f32 {
            let s = start.min(n - 1);
            let e = end.clamp(s + 1, n);
            let mut sum = 0.0_f32;
            for &v in &bands[s..e] {
                sum += sanitize_band(v);
            }
            sum / (e - s) as f32
        };

        [
            shape_magnitude(avg_range(0, low_end)),
            shape_magnitude(avg_range(mid_start, mid_end)),
            shape_magnitude((avg_range(high_start, n) * 1.15).min(1.0)),
        ]
    } else {
        [0.0; 3]
    };

    const ATTACK: f32 = 0.55;
    const RELEASE: f32 = 0.20;

    for _ in 0..steps {
        for (level, &target) in state.levels.iter_mut().zip(targets.iter()) {
            let prev = *level;
            let next = if target >= prev {
                prev + (target - prev) * ATTACK
            } else {
                let decayed = prev + (target - prev) * RELEASE;
                if target == 0.0 && decayed < 0.004 {
                    0.0
                } else {
                    decayed
                }
            };
            *level = next.clamp(0.0, 1.0);
        }
    }
}

/// Paints a compact 3-column physical-pixel pinpoint equalizer inside `rect` matching
/// `paint_ascii_spectrum`'s exact dot geometry. Strictly driven by real FFT `bands`.
pub fn paint_mini_row_meter(
    painter: &Painter,
    rect: Rect,
    bands: &[f32],
    is_playing: bool,
    palette: &AsciiPalette,
    state: &mut AsciiMiniMeterState,
    time_sec: f64,
) {
    let ppp = painter.ctx().pixels_per_point().max(1.0);
    let px = 1.0 / ppp;
    let (dot_px, _gap_px, step_px) = spectrum_dot_geometry(ppp);

    let grid_w_px = 2.0 * step_px + dot_px;
    let rows = ((rect.height() * ppp / step_px).floor() as usize).clamp(4, 6);
    let grid_h_px = (rows as f32 - 1.0) * step_px + dot_px;

    if rect.width() * ppp < grid_w_px || rect.height() * ppp < grid_h_px {
        return;
    }

    let tick = (time_sec.max(0.0) / (SPECTRUM_STEP_MS as f64 / 1000.0)).floor() as u64;
    update_mini_meter_bands(state, bands, is_playing, tick);

    let clip = painter.clip_rect().intersect(rect);
    if clip.width() <= 1.0 || clip.height() <= 1.0 {
        return;
    }
    let p = painter.with_clip_rect(clip);

    let left_px = (rect.center().x * ppp - grid_w_px * 0.5).round();
    let bottom_px = (rect.center().y * ppp + grid_h_px * 0.5)
        .floor()
        .min((rect.bottom() * ppp).floor());
    let top_px = (rect.top() * ppp).ceil();

    let dot_size = vec2(dot_px * px, dot_px * px);
    let body_rgb = opaque_rgb(palette.spectrum_body);
    let peak_rgb = opaque_rgb(palette.spectrum_peak);
    let max_body_rows = rows.saturating_sub(1).max(1);

    for (col, &level) in state.levels.iter().enumerate() {
        let x = (left_px + col as f32 * step_px) * px;

        // Row 0 baseline: always drawn as a quiet pinpoint dot
        let base_y_px = bottom_px - dot_px;
        if base_y_px >= top_px {
            p.rect_filled(
                Rect::from_min_size(pos2(x, base_y_px * px), dot_size),
                egui::Rounding::ZERO,
                palette.spectrum_idle,
            );
        }

        let exact_rows = (level * max_body_rows as f32).clamp(0.0, max_body_rows as f32);
        let active_rows = exact_rows.round() as usize;
        if active_rows == 0 {
            continue;
        }

        for row in 1..=active_rows {
            let y_px = bottom_px - dot_px - row as f32 * step_px;
            if y_px < top_px {
                break;
            }
            let color = if row == active_rows {
                with_alpha(peak_rgb, 242) // ~0.95 crisp top pinpoint
            } else {
                let t = row as f32 / active_rows.max(1) as f32;
                let alpha = ((0.14 + 0.66 * t.powf(1.6)).clamp(0.0, 1.0) * 255.0).round() as u8;
                with_alpha(body_rgb, alpha)
            };
            p.rect_filled(
                Rect::from_min_size(pos2(x, y_px * px), dot_size),
                egui::Rounding::ZERO,
                color,
            );
        }
    }
}

/// Convenience wrapper for virtualized tracklist rows: paints the 3-column mini meter using
/// the per-frame context state and marks the active-row meter visible when inside the viewport.
pub fn paint_mini_row_meter_in_ui(
    ui: &mut Ui,
    rect: Rect,
    bands: &[f32],
    is_playing: bool,
    palette: &AsciiPalette,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let state_id = egui::Id::new(ASCII_MINI_METER_CTX_KEY);
    let vis_id = egui::Id::new(ASCII_MINI_METER_VISIBLE_CTX_KEY);
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<AsciiMiniMeterState>(state_id))
        .unwrap_or_default();
    let time_sec = ui.ctx().input(|i| i.time);
    paint_mini_row_meter(
        ui.painter(),
        rect,
        bands,
        is_playing,
        palette,
        &mut state,
        time_sec,
    );
    ui.ctx().data_mut(|d| {
        d.insert_temp(state_id, state);
        d.insert_temp(vis_id, true);
    });
}

/// Paints crisp 1-physical-pixel vertical ancestor continuation lines and an `L`/`T`
/// connector for nested `Folders` rows. Cleanly returns early when `depth == 0`.
pub fn paint_tree_guides(
    painter: &Painter,
    row_rect: Rect,
    depth: usize,
    indent_width: f32,
    is_last_sibling: bool,
    ancestor_has_next: &[bool],
    palette: &AsciiPalette,
) {
    if depth == 0 || !indent_width.is_finite() || indent_width <= 0.0 {
        return;
    }
    let ppp = painter.ctx().pixels_per_point().max(1.0);
    let px = 1.0 / ppp;
    let stroke_w = if ppp >= 1.75 { 2.0 * px } else { 1.0 * px };
    let half = stroke_w * 0.5;
    let snap_center = |v: f32| ((v * ppp).floor() + 0.5) * px;
    let stroke = Stroke::new(stroke_w, palette.reticle);

    let y_top = row_rect.top();
    let y_bot = row_rect.bottom();
    let y_mid = snap_center(row_rect.center().y);

    // Ancestor vertical continuation lines (bounds-safe even if slice is shorter than depth - 1)
    for d in 0..depth.saturating_sub(1) {
        if ancestor_has_next.get(d).copied().unwrap_or(false) {
            let x = snap_center(row_rect.left() + d as f32 * indent_width + indent_width * 0.5);
            painter.line_segment([pos2(x, y_top), pos2(x, y_bot)], stroke);
        }
    }

    // Current depth L (last sibling) or T (non-last sibling) connector
    let d = depth - 1;
    let cx = snap_center(row_rect.left() + d as f32 * indent_width + indent_width * 0.5);
    let branch_end = snap_center(row_rect.left() + depth as f32 * indent_width - 2.0);
    let stem_end = if is_last_sibling { y_mid + half } else { y_bot };
    painter.line_segment([pos2(cx, y_top), pos2(cx, stem_end)], stroke);
    if branch_end > cx {
        painter.line_segment([pos2(cx - half, y_mid), pos2(branch_end, y_mid)], stroke);
    }
}

#[inline]
fn sanitize_band(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Applies a light noise-floor gate and expansive curve so quiet valleys settle
/// near the baseline while real musical transients spike crisply.
#[inline]
fn shape_magnitude(v: f32) -> f32 {
    const NOISE_FLOOR: f32 = 0.08;
    let gated = ((sanitize_band(v) - NOISE_FLOOR) / (1.0 - NOISE_FLOOR)).clamp(0.0, 1.0);
    gated.powf(1.35)
}

/// Returns `(dot_px, gap_px, step_px)` in exact integer physical pixels for a given `pixels_per_point`.
/// 1px pinpoint dots on 100/125/150% DPI; 2px on 200% HiDPI.
#[inline]
pub fn spectrum_dot_geometry(ppp: f32) -> (f32, f32, f32) {
    let ppp = if ppp.is_finite() && ppp > 0.0 { ppp } else { 1.0 };
    let dot_px: f32 = if ppp >= 1.75 { 2.0 } else { 1.0 };
    let gap_px: f32 = (2.0 * ppp).round().max(2.0);
    (dot_px, gap_px, dot_px + gap_px)
}

/// Resamples real FFT/spectrum `bands` into `cols` smoothed dot-matrix columns with
/// airy transient shaping, 6-column feathered edges, asymmetric smoothing, and brief peak hold.
fn update_spectrum_columns(
    state: &mut AsciiSpectrumState,
    cols: usize,
    bands: &[f32],
    is_playing: bool,
    tick: u64,
) {
    if state.smoothed.len() != cols {
        state.smoothed.resize(cols, 0.0);
        state.peaks.resize(cols, 0.0);
        state.peak_hold_ticks.resize(cols, 0);
        state.raw_scratch.resize(cols, 0.0);
        state.spatial_scratch.resize(cols, 0.0);
    }

    let steps = if !state.initialized {
        state.initialized = true;
        state.last_tick = tick;
        1usize
    } else if tick > state.last_tick {
        let delta = (tick - state.last_tick).min(6) as usize;
        state.last_tick = tick;
        delta
    } else {
        0usize
    };

    if steps == 0 {
        return;
    }

    if is_playing && !bands.is_empty() {
        let n = bands.len();
        if n <= 64 {
            // Smooth linear interpolation across already-binned bands
            let max_idx = (n - 1) as f32;
            for col in 0..cols {
                let u = if cols > 1 {
                    col as f32 / (cols - 1) as f32
                } else {
                    0.0
                };
                let pos = u * max_idx;
                let i0 = (pos.floor() as usize).min(n - 1);
                let i1 = (i0 + 1).min(n - 1);
                let frac = pos - i0 as f32;
                let v0 = sanitize_band(bands[i0]);
                let v1 = sanitize_band(bands[i1]);
                let interp = v0 + (v1 - v0) * frac;
                state.raw_scratch[col] = shape_magnitude(interp);
            }
        } else {
            // Logarithmic frequency binning for raw linear FFT arrays (> 64 bins)
            let ratio = n as f32;
            for col in 0..cols {
                let t0 = col as f32 / cols as f32;
                let t1 = (col + 1) as f32 / cols as f32;
                let b0 = ((ratio.powf(t0) - 1.0).floor() as usize).min(n - 1);
                let b1 = ((ratio.powf(t1) - 1.0).ceil() as usize).clamp(b0 + 1, n);
                let mut max_v = 0.0_f32;
                let mut sum_v = 0.0_f32;
                for &v in &bands[b0..b1] {
                    let s = sanitize_band(v);
                    if s > max_v {
                        max_v = s;
                    }
                    sum_v += s;
                }
                let avg_v = sum_v / (b1 - b0) as f32;
                let combined = (max_v * 0.65 + avg_v * 0.35).clamp(0.0, 1.0);
                state.raw_scratch[col] = shape_magnitude(combined);
            }
        }

        // Tight 3-tap spatial blend [0.06, 0.88, 0.06] + 6-column quadratic edge taper (0.15 -> 1.0)
        for col in 0..cols {
            let left = state.raw_scratch[col.saturating_sub(1)];
            let mid = state.raw_scratch[col];
            let right = state.raw_scratch[(col + 1).min(cols - 1)];
            let blended = 0.06 * left + 0.88 * mid + 0.06 * right;
            let dist_edge = col.min(cols - 1 - col);
            let taper = if dist_edge < 6 {
                let u = dist_edge as f32 / 6.0;
                0.15 + 0.85 * (u * u)
            } else {
                1.0
            };
            state.spatial_scratch[col] = (blended * taper).clamp(0.0, 1.0);
        }
    } else {
        state.spatial_scratch.fill(0.0);
    }

    const ATTACK: f32 = 0.60;
    const RELEASE: f32 = 0.18;
    const PEAK_HOLD_TICKS: u8 = 3;
    const PEAK_DECAY_PER_TICK: f32 = 0.035;

    for _ in 0..steps {
        for col in 0..cols {
            let target = state.spatial_scratch[col];
            let prev = state.smoothed[col];
            let next = if target >= prev {
                prev + (target - prev) * ATTACK
            } else {
                let decayed = prev + (target - prev) * RELEASE;
                if target == 0.0 && decayed < 0.004 {
                    0.0
                } else {
                    decayed
                }
            };
            state.smoothed[col] = next.clamp(0.0, 1.0);

            if next >= state.peaks[col] {
                state.peaks[col] = next;
                state.peak_hold_ticks[col] = PEAK_HOLD_TICKS;
            } else if state.peak_hold_ticks[col] > 0 {
                state.peak_hold_ticks[col] -= 1;
            } else {
                let next_peak = (state.peaks[col] - PEAK_DECAY_PER_TICK).max(next);
                state.peaks[col] = if next == 0.0 && next_peak < 0.004 {
                    0.0
                } else {
                    next_peak
                };
            }
        }
    }
}

/// Paints a sleek, physical-pixel pinpoint dot-matrix spectrum strictly inside `rect`.
/// Never synthesizes fake waves: decays cleanly to a single faint baseline row of pinpoints.
pub fn paint_ascii_spectrum(
    painter: &Painter,
    rect: Rect,
    bands: &[f32],
    is_playing: bool,
    palette: &AsciiPalette,
    state: &mut AsciiSpectrumState,
    time_sec: f64,
) {
    let ppp = painter.ctx().pixels_per_point().max(1.0);
    let px = 1.0 / ppp;
    let (dot_px, _gap_px, step_px) = spectrum_dot_geometry(ppp);

    let draw_h = rect.height().min(30.0);
    if rect.width() * ppp < step_px * 16.0 || draw_h * ppp < step_px * 5.0 {
        return;
    }

    let cols = ((rect.width() * ppp / step_px).floor() as usize).clamp(16, 120);
    let rows = ((draw_h * ppp / step_px).floor() as usize).clamp(5, 16);
    let tick = (time_sec.max(0.0) / (SPECTRUM_STEP_MS as f64 / 1000.0)).floor() as u64;

    update_spectrum_columns(state, cols, bands, is_playing, tick);

    let clip = painter.clip_rect().intersect(rect);
    if clip.width() <= 1.0 || clip.height() <= 1.0 {
        return;
    }
    let p = painter.with_clip_rect(clip);

    // Anchor strictly to bottom-right of `rect` in integer physical pixels (zero clipping).
    let right_px = (rect.right() * ppp).floor();
    let bottom_px = (rect.bottom() * ppp).floor();
    let top_px = (rect.top() * ppp).ceil();
    let grid_w_px = (cols.saturating_sub(1) as f32) * step_px + dot_px;
    let left_px = (right_px - grid_w_px).max((rect.left() * ppp).ceil());

    let dot_size = vec2(dot_px * px, dot_px * px);
    let body_rgb = opaque_rgb(palette.spectrum_body);
    let peak_rgb = opaque_rgb(palette.spectrum_peak);
    let max_body_rows = rows.saturating_sub(1).max(1);

    for col in 0..cols {
        let x_px = left_px + col as f32 * step_px;
        let x = x_px * px;

        // Row 0 baseline: always drawn as a faint pinpoint dot so the meter stays grounded.
        let base_y_px = bottom_px - dot_px;
        if base_y_px >= top_px {
            let base_rect = Rect::from_min_size(pos2(x, base_y_px * px), dot_size);
            p.rect_filled(base_rect, egui::Rounding::ZERO, palette.spectrum_idle);
        }

        let level = state.smoothed[col];
        let peak = state.peaks[col];

        // Lit body dots (rows 1..=active_rows) with steep vertical alpha fade:
        // misty lower base ramping crisply to the active crest, with fractional top row.
        let exact_rows = (level * max_body_rows as f32).clamp(0.0, max_body_rows as f32);
        let full_rows = exact_rows.floor() as usize;
        let frac_rem = exact_rows - full_rows as f32;
        let active_rows = if frac_rem >= 0.08 {
            (full_rows + 1).min(max_body_rows)
        } else {
            full_rows
        };

        for row in 1..=active_rows {
            let y_px = bottom_px - dot_px - row as f32 * step_px;
            if y_px < top_px {
                break;
            }
            let t = row as f32 / active_rows.max(1) as f32;
            let mut alpha_f = 0.08 + 0.68 * t.powf(1.8);
            if row == active_rows && row > full_rows {
                alpha_f *= frac_rem;
            }
            let alpha = (alpha_f.clamp(0.0, 1.0) * 255.0).round() as u8;
            if alpha > 2 {
                let dot_rect = Rect::from_min_size(pos2(x, y_px * px), dot_size);
                p.rect_filled(
                    dot_rect,
                    egui::Rounding::ZERO,
                    with_alpha(body_rgb, alpha),
                );
            }
        }

        // Single floating peak pinpoint hovering crisply at ~0.95 alpha.
        if peak >= 0.05 {
            let peak_row = ((peak * max_body_rows as f32).round() as usize).clamp(1, max_body_rows);
            let y_px = bottom_px - dot_px - peak_row as f32 * step_px;
            if y_px >= top_px {
                let peak_fade = (peak / 0.12).clamp(0.0, 1.0);
                let peak_alpha = (0.95 * peak_fade * 255.0).round() as u8;
                if peak_alpha > 2 {
                    let peak_rect = Rect::from_min_size(pos2(x, y_px * px), dot_size);
                    p.rect_filled(
                        peak_rect,
                        egui::Rounding::ZERO,
                        with_alpha(peak_rgb, peak_alpha),
                    );
                }
            }
        }
    }
}

#[inline]
fn seam_hash(col: usize, tick: u64) -> u64 {
    let mut x = (col as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ tick.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Paints a slim stepped pixel-erosion & pure-ASCII glyph divider strictly inside `rect`.
/// Retains up to 4 width buckets in `cache` so bottom bar + detail headers never thrash.
pub fn paint_ascii_seam_divider(
    painter: &Painter,
    rect: Rect,
    palette: &AsciiPalette,
    theme_key: AsciiThemeKey,
    tick: u64,
    cache: &mut AsciiSeamCache,
) {
    if rect.width() < 8.0 || rect.height() < 4.0 {
        return;
    }

    let cell_w = 7.0_f32;
    let cols = (rect.width() / cell_w).ceil() as usize;

    let slot_idx = if let Some(idx) = cache.slots.iter().position(|s| s.cols == cols) {
        idx
    } else {
        if cache.slots.len() >= MAX_SEAM_CACHE_SLOTS {
            cache.slots.remove(0);
        }
        cache.slots.push(SeamCacheSlot {
            cols,
            last_tick: u64::MAX,
            last_theme_key: AsciiThemeKey::default(),
            step_dirs: Vec::new(),
            galley: None,
        });
        cache.slots.len() - 1
    };

    let slot = &mut cache.slots[slot_idx];
    let needs_rebuild =
        slot.galley.is_none() || tick != slot.last_tick || theme_key != slot.last_theme_key;

    if needs_rebuild {
        slot.step_dirs.clear();
        slot.step_dirs.reserve(cols);
        let mut glyph_line = String::with_capacity(cols);

        for col in 0..cols {
            // Keep stepped geometry mostly static with occasional calm per-column shimmer.
            let static_h = seam_hash(col, 0);
            let phase = (tick.wrapping_add(static_h & 31)) / 8;
            let h = seam_hash(col, phase);

            let step_dir = match static_h & 15 {
                0..=2 => -1, // seam_bottom steps upward into top band
                3..=5 => 1,  // seam_top steps downward into bottom band
                _ => 0,
            };

            let glyph = if (h & 7) == 0 {
                SEAM_GLYPHS[((h >> 3) as usize) % SEAM_GLYPHS.len()]
            } else {
                ' '
            };

            slot.step_dirs.push(step_dir);
            glyph_line.push(glyph);
        }

        let mut job = LayoutJob::default();
        job.append(
            &glyph_line,
            0.0,
            TextFormat {
                font_id: FontId::new(10.0, FontFamily::Monospace),
                color: palette.seam_glyph,
                ..Default::default()
            },
        );
        slot.galley = Some(painter.layout_job(job));
        slot.last_tick = tick;
        slot.last_theme_key = theme_key;
    }

    let p = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    let mid_y = (rect.top() + rect.bottom()) * 0.5;

    // Base split fill: top half = seam_top, bottom half = seam_bottom
    p.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.max.x, mid_y)),
        egui::Rounding::ZERO,
        palette.seam_top,
    );
    p.rect_filled(
        Rect::from_min_max(pos2(rect.min.x, mid_y), rect.max),
        egui::Rounding::ZERO,
        palette.seam_bottom,
    );

    // Stepped 1-cell erosion blocks alternating seam_top and seam_bottom
    let step_h = (rect.height() * 0.36).clamp(2.0, 5.0);
    for (col, &step_dir) in slot.step_dirs.iter().enumerate() {
        let x0 = rect.left() + col as f32 * cell_w;
        let x1 = (x0 + cell_w).min(rect.right());
        if step_dir < 0 {
            p.rect_filled(
                Rect::from_min_max(pos2(x0, mid_y - step_h), pos2(x1, mid_y)),
                egui::Rounding::ZERO,
                palette.seam_bottom,
            );
        } else if step_dir > 0 {
            p.rect_filled(
                Rect::from_min_max(pos2(x0, mid_y), pos2(x1, mid_y + step_h)),
                egui::Rounding::ZERO,
                palette.seam_top,
            );
        }
    }

    // Sparse pure-ASCII glyphs aligned to the seam band
    if let Some(ref galley) = slot.galley {
        let pos = Pos2::new(rect.left(), rect.center().y - galley.size().y * 0.5);
        p.galley(pos, Arc::clone(galley), palette.seam_glyph);
    }
}

/// Convenience helper for detail-view headers: allocates a slim `12px` divider clipped to
/// the detail content width and caches its geometry in `egui`'s temp memory (multi-width safe).
pub fn paint_detail_seam_divider(ui: &mut Ui, theme: &Theme) {
    let w = ui.available_width();
    if w < 16.0 {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(w, 12.0), egui::Sense::hover());
    let pal = AsciiPalette::from_theme(theme);
    let theme_key = AsciiThemeKey::from_theme(theme);
    let tick = (ui.ctx().input(|i| i.time).max(0.0) / (SEAM_STEP_MS as f64 / 1000.0)).floor() as u64;
    let id = egui::Id::new(ASCII_DETAIL_SEAM_CTX_KEY);
    let mut seam_cache = ui
        .ctx()
        .data(|d| d.get_temp::<AsciiSeamCache>(id))
        .unwrap_or_default();
    paint_ascii_seam_divider(ui.painter(), rect, &pal, theme_key, tick, &mut seam_cache);
    ui.ctx().data_mut(|d| d.insert_temp(id, seam_cache));
}

// =============================================================================
// 5. Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, AppearanceSettings};

    #[test]
    fn test_ascii_style_serde_default_and_roundtrip() {
        // Missing ascii_style field must default to Off for backwards compatibility
        let minimal_json = r#"{"theme":"Eclipse"}"#;
        let app: AppearanceSettings =
            serde_json::from_str(minimal_json).expect("deserialize legacy appearance");
        assert_eq!(app.ascii_style, AsciiStyle::Off);

        let full_cfg: AppConfig =
            serde_json::from_str(r#"{"theme":"Eclipse"}"#).expect("deserialize legacy AppConfig");
        assert_eq!(full_cfg.appearance.ascii_style, AsciiStyle::Off);

        // Round-trip "off" and "subtle"
        assert_eq!(serde_json::to_string(&AsciiStyle::Off).unwrap(), "\"off\"");
        assert_eq!(
            serde_json::to_string(&AsciiStyle::Subtle).unwrap(),
            "\"subtle\""
        );
        assert_eq!(
            serde_json::from_str::<AsciiStyle>("\"off\"").unwrap(),
            AsciiStyle::Off
        );
        assert_eq!(
            serde_json::from_str::<AsciiStyle>("\"subtle\"").unwrap(),
            AsciiStyle::Subtle
        );
    }

    #[test]
    fn test_ascii_palette_flat_and_oled_seam_guard() {
        // Case 1: Pure-black OLED theme where canvas, player_bar, and surface_hover are all #000000
        let mut oled = Theme::eclipse_dark(None);
        oled.bg_canvas = Color32::BLACK;
        oled.bg_player_bar = Color32::BLACK;
        oled.bg_surface = Color32::BLACK;
        oled.surface_hover = Color32::BLACK;
        let pal_oled = AsciiPalette::from_theme(&oled);
        assert_ne!(
            pal_oled.seam_top, pal_oled.seam_bottom,
            "pure-black OLED seam_top and seam_bottom must remain distinct"
        );

        // Case 2: Flat theme (Obsidian Mono where bg_canvas == bg_player_bar == #0A0A0C)
        let flat = Theme::obsidian_mono();
        assert_eq!(flat.bg_canvas, flat.bg_player_bar);
        let pal_flat = AsciiPalette::from_theme(&flat);
        assert_ne!(
            pal_flat.seam_top, pal_flat.seam_bottom,
            "flat theme seam_top and seam_bottom must substitute raised surface"
        );
    }

    #[test]
    fn test_ascii_palette_adaptive_accent_contrast_guard() {
        // Pitch-black accent on dark card must be lifted for legibility
        let mut dark = Theme::eclipse_dark(Some([0, 0, 0]));
        dark.bg_surface = Color32::from_rgb(16, 16, 20);
        let pal_dark = AsciiPalette::from_theme(&dark);
        let delta_dark =
            (perceived_luminance(pal_dark.spectrum_body) - perceived_luminance(dark.bg_surface))
                .abs();
        assert!(
            delta_dark >= MIN_SPECTRUM_LUM_DELTA - 0.02,
            "dark card black accent must lift spectrum_body (got delta {delta_dark:.3})"
        );

        // Pure-white accent on light card must be darkened for legibility
        let mut light = Theme::eclipse_dark(Some([255, 255, 255]));
        light.bg_canvas = Color32::from_rgb(245, 245, 248);
        light.bg_surface = Color32::from_rgb(252, 252, 255);
        light.bg_player_bar = Color32::from_rgb(232, 232, 238);
        light.text_primary = Color32::from_rgb(20, 22, 28);
        light.text_muted = Color32::from_rgb(100, 106, 118);
        let pal_light = AsciiPalette::from_theme(&light);
        let delta_light = (perceived_luminance(pal_light.spectrum_body)
            - perceived_luminance(light.bg_surface))
        .abs();
        assert!(
            delta_light >= MIN_SPECTRUM_LUM_DELTA - 0.02,
            "light card white accent must darken spectrum_body (got delta {delta_light:.3})"
        );
    }

    #[test]
    fn test_ascii_palette_light_theme_polarity() {
        let mut light = Theme::eclipse_dark(Some([90, 70, 220]));
        light.bg_canvas = Color32::from_rgb(244, 244, 247);
        light.bg_surface = Color32::from_rgb(255, 255, 255);
        light.bg_player_bar = Color32::from_rgb(230, 232, 238);
        light.text_primary = Color32::from_rgb(18, 20, 26);
        light.text_muted = Color32::from_rgb(110, 114, 124);

        let pal = AsciiPalette::from_theme(&light);
        // Corona, bracket, and seam_glyph must derive from dark ink (text_primary), not white
        let [cr, cg, cb, ca] = pal.corona.to_srgba_unmultiplied();
        let [br, bg, bb, ba] = pal.bracket.to_srgba_unmultiplied();
        let [sr, sg, sb, sa] = pal.seam_glyph.to_srgba_unmultiplied();
        assert!(ca > 0 && ca <= 105, "light corona alpha should be halftone-subtle ({ca})");
        assert!(
            cr < 60 && cg < 60 && cb < 60,
            "light corona must use dark ink RGB, got ({cr},{cg},{cb})"
        );
        assert!((51..90).contains(&ba), "light bracket alpha should be ~24-30%, got {ba}");
        assert!(
            br < 60 && bg < 60 && bb < 60,
            "light bracket must use dark ink text_primary RGB, got ({br},{bg},{bb})"
        );
        assert!(sa > 0, "light seam_glyph must be visible");
        assert!(
            sr < 60 && sg < 60 && sb < 60,
            "light seam_glyph must use dark ink RGB, got ({sr},{sg},{sb})"
        );

        // Dark theme bracket must use bright text_primary RGB at ~28-34% alpha
        let dark = Theme::eclipse_dark(None);
        let dark_pal = AsciiPalette::from_theme(&dark);
        let [dr, dg, db, da] = dark_pal.bracket.to_srgba_unmultiplied();
        assert!((70..=95).contains(&da), "dark bracket alpha should be ~28-34%, got {da}");
        assert!(
            dr > 200 && dg > 200 && db > 200,
            "dark bracket must preserve light text_primary RGB, got ({dr},{dg},{db})"
        );
    }

    #[test]
    fn test_white_alpha_mask_integrity() {
        let dot = generate_dot_grid_image();
        let mut dot_lit = 0usize;
        for &p in &dot.pixels {
            if p.a() != 0 {
                assert_eq!(
                    (p.r(), p.g(), p.b()),
                    (255, 255, 255),
                    "DotGrid lit pixel must have pure white RGB for exact GPU tinting"
                );
                dot_lit += 1;
            }
        }
        assert_eq!(dot_lit, 1, "DotGrid tile should have exactly 1 lit dot pixel");

        let mut cache = AsciiCache::default();
        for &t in &[0.0_f64, 1.25, 3.75] {
            assert!(cache.update_corona_image(160, t, 0.35, true));
            let corona = cache.corona_image.as_ref().expect("corona buffer initialized");
            let mut corona_lit = 0usize;
            for &p in &corona.pixels {
                if p.a() != 0 {
                    assert_eq!(
                        p,
                        Color32::from_white_alpha(p.a()),
                        "DitheredEclipse lit pixel must be strictly Color32::from_white_alpha(alpha)"
                    );
                    let [r, g, b, _] = p.to_srgba_unmultiplied();
                    assert_eq!(
                        (r, g, b),
                        (255, 255, 255),
                        "DitheredEclipse lit pixel unmultiplied RGB must be pure white"
                    );
                    corona_lit += 1;
                }
            }
            assert!(corona_lit > 100, "DitheredEclipse should have lit corona pixels at t={t}");

            // Verify center inside occulting disc, all 4 corners, and outer perimeter stay transparent
            let center_pixel = corona.pixels[80 * 160 + 80];
            assert_eq!(center_pixel.a(), 0, "Occulting disc interior must have alpha == 0");
            for (x, y) in [(0, 0), (159, 0), (0, 159), (159, 159)] {
                assert_eq!(
                    corona.pixels[y * 160 + x].a(),
                    0,
                    "Corner ({x},{y}) must remain alpha == 0 at t={t}"
                );
            }
            for i in 0..160 {
                assert_eq!(corona.pixels[i].a(), 0, "Top edge must dissolve to alpha == 0");
                assert_eq!(
                    corona.pixels[159 * 160 + i].a(),
                    0,
                    "Bottom edge must dissolve to alpha == 0"
                );
                assert_eq!(corona.pixels[i * 160].a(), 0, "Left edge must dissolve to alpha == 0");
                assert_eq!(
                    corona.pixels[i * 160 + 159].a(),
                    0,
                    "Right edge must dissolve to alpha == 0"
                );
            }
        }
    }

    #[test]
    fn test_ascii_repaint_interval_gates_visibility_and_mode() {
        // Off or hidden/minimized -> None (even when eclipse or playback is active)
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Off, true, true, true, true, true, true),
            None
        );
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, false, true, true, true, true, true),
            None
        );
        // Live tabs (Home / Now Playing): playing OR spectrum decaying -> 48ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, true, false, true, false, true),
            Some(Duration::from_millis(48))
        );
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, true, false, false, true, false),
            Some(Duration::from_millis(48))
        );
        // Home paused & spectrum settled, but cursor flare or bass is active/decaying -> 66ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, true, false, false, false, true),
            Some(Duration::from_millis(66))
        );
        // Live tab paused & fully settled -> 120ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, true, false, false, false, false),
            Some(Duration::from_millis(120))
        );
        // Tracklist tab with visible active-row mini meter: playing OR decaying -> 48ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, false, true, true, false, false),
            Some(Duration::from_millis(48))
        );
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, false, true, false, true, false),
            Some(Duration::from_millis(48))
        );
        // Tracklist tab with visible active-row mini meter paused & settled -> 120ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, false, true, false, false, false),
            Some(Duration::from_millis(120))
        );
        // Tracklist or static tab scrolled away (has_visible_active_meter == false) while playing -> 120ms
        assert_eq!(
            ascii_repaint_interval(AsciiStyle::Subtle, true, false, false, true, true, false),
            Some(Duration::from_millis(120))
        );
    }

    #[test]
    fn test_seam_divider_multi_width_cache_retains_alternating_buckets() {
        let ctx = egui::Context::default();
        let theme = Theme::eclipse_dark(None);
        let pal = AsciiPalette::from_theme(&theme);
        let key = AsciiThemeKey::from_theme(&theme);
        let mut cache = AsciiSeamCache::default();

        let wide = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 13.0));
        let detail = Rect::from_min_size(pos2(0.0, 40.0), vec2(680.0, 12.0));

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // Alternate between bottom-bar width and detail-header width across frames
                for _ in 0..4 {
                    paint_ascii_seam_divider(ui.painter(), wide, &pal, key, 10, &mut cache);
                    paint_ascii_seam_divider(ui.painter(), detail, &pal, key, 10, &mut cache);
                }
            });
        });

        assert_eq!(
            cache.cached_width_count(),
            2,
            "alternating bottom-bar and detail widths must retain both cache slots"
        );
    }

    #[test]
    fn test_polar_reticle_hover_ring_and_helpers_geometry_safety() {
        let ctx = egui::Context::default();
        let theme = Theme::eclipse_dark(None);
        let pal = AsciiPalette::from_theme(&theme);

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let center = pos2(120.0, 120.0);
                // Non-positive and non-finite radii/rects/offsets must early-return cleanly without panic
                for bad_r in [0.0_f32, -12.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                    paint_polar_reticle(ui.painter(), center, bad_r, &pal, true);
                    paint_hover_ring(ui.painter(), center, bad_r, &pal);
                    paint_corner_brackets_with_offset(
                        ui.painter(),
                        Rect::from_min_size(pos2(10.0, 10.0), vec2(bad_r, 80.0)),
                        &pal,
                        6.0,
                    );
                    paint_corner_brackets_with_offset(
                        ui.painter(),
                        Rect::from_min_size(pos2(10.0, 10.0), vec2(80.0, 80.0)),
                        &pal,
                        bad_r,
                    );
                }
                paint_polar_reticle(ui.painter(), center, 36.0, &pal, false);
                paint_polar_reticle(ui.painter(), center, 36.0, &pal, true);
                paint_hover_ring(ui.painter(), center, 44.0, &pal);
                paint_corner_brackets(
                    ui.painter(),
                    Rect::from_min_size(pos2(20.0, 20.0), vec2(160.0, 160.0)),
                    &pal,
                );
                paint_corner_brackets_with_offset(
                    ui.painter(),
                    Rect::from_min_size(pos2(20.0, 20.0), vec2(96.0, 96.0)),
                    &pal,
                    4.0,
                );
                paint_tab_header(
                    ui,
                    "Albums",
                    Some("109 ALBUMS"),
                    &pal,
                    theme.text_primary,
                    |_| {},
                );
                paint_ascii_empty_state(ui, &pal, "NO ALBUMS FOUND");
            });
        });
    }

    #[test]
    fn test_ascii_paint_helpers_and_texture_reuse_across_themes() {
        let ctx = egui::Context::default();
        let mut cache = AsciiCache::default();
        let dark = Theme::eclipse_dark(None);
        let nord = Theme::nord_frost();
        let mut dot_id_1 = None;
        let mut dot_id_2 = None;
        let mut corona_id_1 = None;
        let mut corona_id_2 = None;

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let pal1 = AsciiPalette::from_theme(&dark);
                let key1 = AsciiThemeKey::from_theme(&dark);
                let full_panel = Rect::from_min_size(pos2(0.0, 0.0), vec2(720.0, 480.0));
                let banner = Rect::from_min_size(pos2(0.0, 0.0), vec2(720.0, 90.0));
                paint_dot_grid(ui.painter(), full_panel, &pal1, &mut cache);
                paint_dithered_eclipse(
                    ui.painter(),
                    banner,
                    full_panel,
                    &pal1,
                    &mut cache,
                    1.0,
                    &[0.8, 0.6, 0.4, 0.2, 0.1],
                    true,
                    Some(pos2(480.0, 45.0)),
                );
                dot_id_1 = cache.dot_grid_tex.as_ref().map(|h| h.id());
                corona_id_1 = cache.corona_tex.as_ref().map(|(_, h)| h.id());

                paint_ascii_section_header(ui, "01", "ON REPEAT", 11.0, dark.text_muted, &pal1);
                paint_corner_brackets(
                    ui.painter(),
                    Rect::from_min_size(pos2(10.0, 100.0), vec2(180.0, 180.0)),
                    &pal1,
                );
                paint_ascii_spectrum(
                    ui.painter(),
                    Rect::from_min_size(pos2(200.0, 100.0), vec2(200.0, 64.0)),
                    &[0.2, 0.6, 0.9, 0.4, 0.1],
                    true,
                    &pal1,
                    &mut cache.spectrum,
                    1.0,
                );
                // Paused / empty bands decay cleanly to idle floor without panic
                paint_ascii_spectrum(
                    ui.painter(),
                    Rect::from_min_size(pos2(200.0, 100.0), vec2(200.0, 64.0)),
                    &[],
                    false,
                    &pal1,
                    &mut cache.spectrum,
                    2.0,
                );
                paint_ascii_seam_divider(
                    ui.painter(),
                    Rect::from_min_size(pos2(0.0, 300.0), vec2(720.0, 13.0)),
                    &pal1,
                    key1,
                    5,
                    &mut cache.seam,
                );

                // Theme switch reuses identical GPU mask TextureIds (zero re-upload)
                let pal2 = AsciiPalette::from_theme(&nord);
                let key2 = AsciiThemeKey::from_theme(&nord);
                paint_dot_grid(ui.painter(), full_panel, &pal2, &mut cache);
                paint_dithered_eclipse(
                    ui.painter(),
                    banner,
                    full_panel,
                    &pal2,
                    &mut cache,
                    1.5,
                    &[],
                    false,
                    None,
                );
                dot_id_2 = cache.dot_grid_tex.as_ref().map(|h| h.id());
                corona_id_2 = cache.corona_tex.as_ref().map(|(_, h)| h.id());
                paint_ascii_seam_divider(
                    ui.painter(),
                    Rect::from_min_size(pos2(0.0, 300.0), vec2(720.0, 13.0)),
                    &pal2,
                    key2,
                    5,
                    &mut cache.seam,
                );
            });
        });

        assert_eq!(dot_id_1, dot_id_2, "DotGrid texture must not re-upload on theme switch");
        assert_eq!(
            corona_id_1, corona_id_2,
            "DitheredEclipse texture must not re-upload on theme switch"
        );
    }

    #[test]
    fn test_dot_matrix_spectrum_linear_and_log_binning_and_taper() {
        // 1. Expansive noise-floor curve & NaN/Inf resilience
        assert_eq!(shape_magnitude(0.05), 0.0, "below 0.08 noise floor must gate to 0");
        assert_eq!(shape_magnitude(f32::NAN), 0.0);
        assert_eq!(shape_magnitude(f32::NEG_INFINITY), 0.0);
        assert_eq!(shape_magnitude(f32::INFINITY), 0.0);
        assert!(
            shape_magnitude(0.25) < 0.15 && shape_magnitude(0.92) > 0.85,
            "expansive curve must keep valleys low and transients sharp"
        );

        // 2. <= 64 bands: smooth linear interpolation + 6-column quadratic edge taper
        let mut state_flat = AsciiSpectrumState::default();
        let flat_48 = vec![0.85_f32; 48];
        update_spectrum_columns(&mut state_flat, 40, &flat_48, true, 1);
        assert_eq!(state_flat.smoothed.len(), 40);
        for i in 0..5 {
            assert!(
                state_flat.smoothed[i] < state_flat.smoothed[i + 1],
                "left 6-column taper must increase monotonically at col {i}: {:?}",
                &state_flat.smoothed[0..7]
            );
            assert!(
                state_flat.smoothed[39 - i] < state_flat.smoothed[38 - i],
                "right 6-column taper must increase monotonically from right edge at offset {i}"
            );
        }

        // 3. > 64 bands: logarithmic binning spreads low-bin energy across multiple bass columns
        let mut state_log = AsciiSpectrumState::default();
        let mut raw_fft = vec![0.0_f32; 256];
        for v in raw_fft.iter_mut().take(8) {
            *v = 1.0;
        }
        update_spectrum_columns(&mut state_log, 32, &raw_fft, true, 1);
        let active_bass_cols = state_log
            .smoothed
            .iter()
            .take(12)
            .filter(|&&v| v > 0.10)
            .count();
        assert!(
            active_bass_cols >= 6,
            "log binning must distribute bass across multiple columns, got {active_bass_cols}"
        );
        assert!(
            state_log.smoothed.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "all smoothed spectrum outputs must be finite and in [0, 1]"
        );
    }

    #[test]
    fn test_dot_matrix_spectrum_peak_hold_and_idle_decay() {
        let mut state = AsciiSpectrumState::default();
        let loud = vec![0.92_f32; 48];
        // Drive up to a strong peak
        for t in 1..=6 {
            update_spectrum_columns(&mut state, 28, &loud, true, t);
        }
        let peak_mid = state.peaks[14];
        assert!(peak_mid > 0.75, "expected strong peak after attack, got {peak_mid}");

        // Pause playback: peak must hold during 3-tick hang while smoothed decays immediately
        update_spectrum_columns(&mut state, 28, &loud, false, 7);
        assert!(
            state.smoothed[14] < peak_mid,
            "smoothed level must release immediately on pause"
        );
        assert!(
            (state.peaks[14] - peak_mid).abs() < 1e-5,
            "peak must hold during initial hang ticks"
        );

        // Advance well past hold + decay -> must settle strictly to 0.0 (no fake waves)
        for t in 8..=65 {
            update_spectrum_columns(&mut state, 28, &[], false, t);
        }
        assert!(
            state.smoothed.iter().all(|&v| v == 0.0) && state.peaks.iter().all(|&v| v == 0.0),
            "paused/empty spectrum must decay strictly to 0.0"
        );
    }

    #[test]
    fn test_dot_matrix_spectrum_physical_pixels_and_cover_tint_contrast() {
        // Verify exact physical-pixel sizing: 1px at 1.0/1.25/1.5 DPI, 2px at 2.0 HiDPI
        for (ppp, expected_dot) in [(1.0_f32, 1.0_f32), (1.25, 1.0), (1.5, 1.0), (2.0, 2.0)] {
            let (dot_px, gap_px, step_px) = spectrum_dot_geometry(ppp);
            assert_eq!(dot_px, expected_dot, "unexpected dot_px at ppp={ppp}");
            assert!(gap_px >= 2.0, "gap_px must be >= 2px at ppp={ppp}");
            assert_eq!(step_px, dot_px + gap_px);
        }

        // Verify bottom-anchored non-clipping paint, NaN-safety, and zero buffer reallocation
        let mono = Theme::obsidian_mono();
        let cover_blue = Color32::from_rgb(76, 154, 240);
        let pal = AsciiPalette::from_theme(&mono).with_cover_accent(Some(cover_blue), &mono);
        // Obsidian Mono's pure-white accent should acquire a restrained chromatic hue from cover art
        let [br, bg, bb, _] = pal.spectrum_body.to_srgba_unmultiplied();
        assert!(
            bb > br + 15 && bb > bg,
            "cover-art tint should shift flat white theme accent toward cover hue, got ({br},{bg},{bb})"
        );
        // Contrast guard still holds for pitch-black cover accent on dark card
        let dark_cover_pal =
            AsciiPalette::from_theme(&mono).with_cover_accent(Some(Color32::BLACK), &mono);
        let delta = (perceived_luminance(dark_cover_pal.spectrum_body)
            - perceived_luminance(mono.bg_surface))
        .abs();
        assert!(
            delta >= MIN_SPECTRUM_LUM_DELTA - 0.02,
            "cover accent contrast guard must protect dark cover on dark card (delta={delta:.3})"
        );

        let mut bands = vec![0.65_f32; 48];
        bands[5] = f32::NAN;
        bands[10] = f32::INFINITY;
        bands[15] = -0.5;
        let mut state = AsciiSpectrumState::default();

        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = Rect::from_min_size(pos2(12.3, 40.7), vec2(215.0, 58.0));
                    paint_ascii_spectrum(ui.painter(), rect, &bands, true, &pal, &mut state, 1.0);
                    let cap_before = state.smoothed.capacity();
                    paint_ascii_spectrum(ui.painter(), rect, &bands, true, &pal, &mut state, 1.2);
                    assert_eq!(
                        state.smoothed.capacity(),
                        cap_before,
                        "steady-width spectrum must not reallocate buffers"
                    );
                    assert!(
                        state.smoothed.iter().all(|v| v.is_finite())
                            && state.peaks.iter().all(|v| v.is_finite()),
                        "spectrum outputs must remain NaN-free"
                    );
                });
            });
        }
    }

    #[test]
    fn test_format_track_index() {
        assert_eq!(format_track_index(1, 10), "001");
        assert_eq!(format_track_index(42, 330), "042");
        assert_eq!(format_track_index(999, 999), "999");
        assert_eq!(format_track_index(5, 1200), "0005");
        assert_eq!(format_track_index(1200, 1200), "1200");
        assert_eq!(format_track_index(1, 0), "001");
    }

    #[test]
    fn test_mini_row_meter_three_band_aggregation_and_decay() {
        let mut state = AsciiMiniMeterState::default();
        assert!(!state.is_decaying());

        // Single-band input must not panic and must produce finite values in 0..=1
        update_mini_meter_bands(&mut state, &[0.85], true, 1);
        for v in state.levels() {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
        }
        assert!(state.is_decaying());

        // Skewed / dirty FFT input with NaN, Inf, and negatives
        let dirty = [0.95, f32::NAN, -0.4, 0.5, f32::INFINITY, 0.2, 0.75, 0.1];
        update_mini_meter_bands(&mut state, &dirty, true, 2);
        for v in state.levels() {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
        }

        // Same tick must not double-step
        let snapshot = state.levels();
        update_mini_meter_bands(&mut state, &[], false, 2);
        assert_eq!(state.levels(), snapshot);

        // Paused / empty bands decay cleanly to [0.0; 3] and clear is_decaying
        for tick in 3..60 {
            update_mini_meter_bands(&mut state, &[], false, tick);
        }
        assert_eq!(state.levels(), [0.0, 0.0, 0.0]);
        assert!(!state.is_decaying());

        // Paint across DPI scales without panicking (including tiny/degenerate rects)
        let theme = Theme::eclipse_dark(None);
        let pal = AsciiPalette::from_theme(&theme);
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    paint_mini_row_meter(
                        ui.painter(),
                        Rect::from_min_size(pos2(10.0, 20.0), vec2(28.0, 20.0)),
                        &dirty,
                        true,
                        &pal,
                        &mut state,
                        1.0,
                    );
                    // Degenerate rect is cleanly ignored
                    paint_mini_row_meter(
                        ui.painter(),
                        Rect::from_min_size(pos2(10.0, 20.0), vec2(2.0, 2.0)),
                        &dirty,
                        true,
                        &pal,
                        &mut state,
                        1.1,
                    );
                });
            });
        }
    }

    #[test]
    fn test_paint_tree_guides_safety() {
        let theme = Theme::eclipse_dark(None);
        let pal = AsciiPalette::from_theme(&theme);
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(1.25);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let row = Rect::from_min_size(pos2(24.0, 40.0), vec2(320.0, 34.0));
                // depth == 0 is a clean no-op
                paint_tree_guides(ui.painter(), row, 0, 18.0, false, &[], &pal);
                // Short/mismatched ancestor slice never panics
                paint_tree_guides(ui.painter(), row, 4, 18.0, false, &[true], &pal);
                paint_tree_guides(ui.painter(), row, 3, 18.0, true, &[true, false], &pal);
                // Invalid indent width is safely ignored
                paint_tree_guides(ui.painter(), row, 1, 0.0, true, &[], &pal);
                paint_tree_guides(ui.painter(), row, 1, f32::NAN, true, &[], &pal);
            });
        });
    }

    #[test]
    fn test_eclipse_live_morph_cursor_flare_throttle_and_bass_decay() {
        let size = 160usize;
        let mut cache = AsciiCache::default();

        // 1. Live morphing (t=0.0 vs t=2.5) and long-uptime / non-finite safety
        assert!(cache.update_corona_image(size, 0.0, 0.0, false));
        let frame_t0 = cache.corona_image.as_ref().unwrap().pixels.clone();

        assert!(cache.update_corona_image(size, 2.5, 0.0, false));
        let frame_t25 = cache.corona_image.as_ref().unwrap().pixels.clone();

        let changed_pixels = frame_t0
            .iter()
            .zip(frame_t25.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed_pixels > 50,
            "live corona must morph between t=0.0 and t=2.5 (only {changed_pixels} pixels changed)"
        );

        for &t in &[1_000_000.0_f64, -42.0, f64::NAN, f64::INFINITY] {
            cache.last_upload_time = None;
            assert!(cache.update_corona_image(size, t, f32::NAN, false));
            let img = cache.corona_image.as_ref().unwrap();
            assert_eq!(img.pixels[80 * size + 80].a(), 0);
            for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
                assert_eq!(img.pixels[y * size + x].a(), 0);
            }
            let lit = img.pixels.iter().filter(|p| p.a() != 0).count();
            assert!(lit > 100, "corona must stay valid and populated at t={t}");
        }

        // 2. Upload throttle: repeated calls within the step interval must not increment upload_count
        let mut throttle_cache = AsciiCache::default();
        assert!(throttle_cache.update_corona_image(size, 10.0, 0.0, true));
        let initial_uploads = throttle_cache.upload_count;
        assert_eq!(initial_uploads, 1);

        // Within active step (0.060s) -> throttled
        assert!(!throttle_cache.update_corona_image(size, 10.02, 0.2, true));
        assert!(!throttle_cache.update_corona_image(size, 10.05, 0.4, true));
        assert_eq!(throttle_cache.upload_count, initial_uploads);

        // Past active step (0.060s) -> updates
        assert!(throttle_cache.update_corona_image(size, 10.07, 0.4, true));
        assert_eq!(throttle_cache.upload_count, initial_uploads + 1);

        // Within idle step (0.100s) -> throttled; past idle step -> updates
        assert!(!throttle_cache.update_corona_image(size, 10.14, 0.0, false));
        assert_eq!(throttle_cache.upload_count, initial_uploads + 1);
        assert!(throttle_cache.update_corona_image(size, 10.18, 0.0, false));
        assert_eq!(throttle_cache.upload_count, initial_uploads + 2);

        // 3. Cursor directional flare (+x boosts right half vs -x at identical timestamp) & None decay
        let center = pos2(300.0, 100.0);
        let diameter = 180.0_f32;
        let eval_right_half_alpha = |hover_x: f32| -> u64 {
            let mut c = AsciiCache::default();
            for step in 0..12 {
                c.update_eclipse_cursor(
                    step as f64 * 0.05,
                    center,
                    diameter,
                    Some(pos2(hover_x, center.y)),
                );
            }
            assert!(c.cursor_strength > 0.7);
            assert!(c.is_eclipse_active());
            assert!(c.update_corona_image(size, 1.5, 0.0, true));
            let img = c.corona_image.as_ref().unwrap();
            let mut sum = 0u64;
            for y in 0..size {
                for x in (size / 2)..size {
                    sum += img.pixels[y * size + x].a() as u64;
                }
            }
            sum
        };

        let right_when_hover_pos_x = eval_right_half_alpha(center.x + 80.0);
        let right_when_hover_neg_x = eval_right_half_alpha(center.x - 80.0);
        assert!(
            right_when_hover_pos_x > right_when_hover_neg_x,
            "hovering along +x must boost right-half corona ({right_when_hover_pos_x} vs {right_when_hover_neg_x})"
        );

        // Decay back to 0.0 when pointer leaves (None)
        let mut cursor_cache = AsciiCache::default();
        for step in 0..10 {
            cursor_cache.update_eclipse_cursor(
                step as f64 * 0.05,
                center,
                diameter,
                Some(pos2(center.x + 70.0, center.y)),
            );
        }
        assert!(cursor_cache.is_eclipse_active());
        let mut t = 0.5;
        for _ in 0..60 {
            t += 0.1;
            cursor_cache.update_eclipse_cursor(t, center, diameter, None);
        }
        assert_eq!(cursor_cache.cursor_strength, 0.0);
        assert!(!cursor_cache.is_eclipse_active());

        // 4. update_eclipse_bass: dt-independence, no double-step, huge dt clamping, clean decay
        let mut bass_cache = AsciiCache::default();
        assert!(!bass_cache.is_eclipse_decaying());
        assert!(!bass_cache.is_eclipse_active());

        // Seed timestamp on first call
        let b0 = bass_cache.update_eclipse_bass(10.0, &[0.9, 0.85, 0.2, 0.1, 0.05], true);
        assert_eq!(b0, 0.0);

        // Advance with real bass energy
        let b1 = bass_cache.update_eclipse_bass(10.05, &[0.9, 0.85, 0.2, 0.1, 0.05], true);
        assert!(b1 > 0.0 && b1 <= 1.0 && b1.is_finite());
        assert!(bass_cache.is_eclipse_decaying());
        assert!(bass_cache.is_eclipse_active());

        // Identical time_sec twice must not double-step
        let b1_repeat = bass_cache.update_eclipse_bass(10.05, &[], false);
        assert_eq!(b1_repeat, b1);

        // Huge dt jump is clamped safely without NaN or overflow
        let b_jump = bass_cache.update_eclipse_bass(110_000.0, &[f32::NAN, 0.95, 0.3], true);
        assert!(b_jump.is_finite() && (0.0..=1.0).contains(&b_jump));

        // Paused / empty bands decay cleanly to 0.0 and clear is_eclipse_decaying / is_eclipse_active
        let mut bt = 110_000.0;
        for _ in 0..60 {
            bt += 0.1;
            bass_cache.update_eclipse_bass(bt, &[], false);
        }
        assert_eq!(bass_cache.eclipse_bass, 0.0);
        assert!(!bass_cache.is_eclipse_decaying());
        assert!(!bass_cache.is_eclipse_active());
    }
}
