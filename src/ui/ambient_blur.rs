use crate::config::{FullscreenBackground, FullscreenBlurIntensity};
use egui::{Color32, Context, Painter, Rect, TextureHandle, TextureId, TextureOptions};

/// Neutral frosted ice-slate fallback when cover art is grayscale, missing, or loading.
pub const FROSTED_ICE_SLATE: Color32 = Color32::from_rgb(196, 208, 224);

/// Converts an `sRGB` `Color32` to `(hue_deg [0..360), saturation [0..1], lightness [0..1])`.
pub fn rgb_to_hsl(c: Color32) -> (f32, f32, f32) {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-5 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-5 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-5 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h = (h * 60.0).rem_euclid(360.0);
    (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Converts HSL (`h` in `[0..360)`, `s` and `l` in `[0..1]`) back to `Color32`.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color32 {
    let h = h.rem_euclid(360.0) / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s < 1e-5 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return Color32::from_rgb(v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 0.5 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    Color32::from_rgb(
        (hue_to_rgb(h + 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8,
        (hue_to_rgb(h) * 255.0).round().clamp(0.0, 255.0) as u8,
        (hue_to_rgb(h - 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Extracts a readable, vibrant adaptive accent from RGBA pixel bytes using hue clustering.
/// Ignores dark shadows and white highlights, normalizes lightness to `0.58..=0.68` and
/// saturation to `0.35..=0.78`, and falls back to `FROSTED_ICE_SLATE` on monochrome/missing art.
pub fn extract_adaptive_accent_from_rgba(rgba: &[u8]) -> Color32 {
    const BINS: usize = 36;
    let mut weights = [0.0f32; BINS];
    let mut sum_sin = [0.0f32; BINS];
    let mut sum_cos = [0.0f32; BINS];
    let mut sum_s = [0.0f32; BINS];
    let mut sum_l = [0.0f32; BINS];
    let mut max_sat = 0.0f32;

    for px in rgba.as_chunks::<4>().0 {
        if px[3] < 128 {
            continue;
        }
        let (h, s, l) = rgb_to_hsl(Color32::from_rgb(px[0], px[1], px[2]));
        if l > 0.10 && l < 0.94 {
            max_sat = max_sat.max(s);
        }
        if s < 0.12 || l < 0.16 || l > 0.90 {
            continue;
        }
        let midtone_bias = (1.0 - (l - 0.56).abs() * 1.15).max(0.15);
        let w = s * s * midtone_bias;
        let bin = ((h / 10.0).floor() as usize).min(BINS - 1);
        let rad = h.to_radians();
        weights[bin] += w;
        sum_sin[bin] += rad.sin() * w;
        sum_cos[bin] += rad.cos() * w;
        sum_s[bin] += s * w;
        sum_l[bin] += l * w;
    }

    if max_sat < 0.12 {
        return FROSTED_ICE_SLATE;
    }

    // 3-bin circular smoothing so neighboring vibrant hues win cleanly over noisy outliers
    let mut best_bin = 0usize;
    let mut best_score = 0.0f32;
    for b in 0..BINS {
        let prev = (b + BINS - 1) % BINS;
        let next = (b + 1) % BINS;
        let score = weights[prev] * 0.5 + weights[b] + weights[next] * 0.5;
        if score > best_score {
            best_score = score;
            best_bin = b;
        }
    }

    if best_score < 1e-4 {
        return FROSTED_ICE_SLATE;
    }

    let prev = (best_bin + BINS - 1) % BINS;
    let next = (best_bin + 1) % BINS;
    let total_w = weights[prev] + weights[best_bin] + weights[next];
    if total_w < 1e-5 {
        return FROSTED_ICE_SLATE;
    }

    let avg_sin = sum_sin[prev] + sum_sin[best_bin] + sum_sin[next];
    let avg_cos = sum_cos[prev] + sum_cos[best_bin] + sum_cos[next];
    let hue = avg_sin.atan2(avg_cos).to_degrees().rem_euclid(360.0);
    let sat = ((sum_s[prev] + sum_s[best_bin] + sum_s[next]) / total_w).clamp(0.35, 0.78);
    let light = ((sum_l[prev] + sum_l[best_bin] + sum_l[next]) / total_w).clamp(0.58, 0.68);
    hsl_to_rgb(hue, sat, light)
}

pub fn extract_adaptive_accent_from_bytes(raw_bytes: Option<&[u8]>) -> Color32 {
    let Some(bytes) = raw_bytes else {
        return FROSTED_ICE_SLATE;
    };
    let Ok(img) = image::load_from_memory(bytes) else {
        return FROSTED_ICE_SLATE;
    };
    let thumb = img.thumbnail_exact(48, 48).to_rgba8();
    extract_adaptive_accent_from_rgba(thumb.as_raw())
}

/// Cache for ambient blurred artwork backgrounds.
/// Caches the generated blurred texture and extracted adaptive accent across frames,
/// regenerating only when the track changes so FPS stays 60+.
pub struct AmbientBlurCache {
    current_key: Option<String>,
    blur_intensity: FullscreenBlurIntensity,
    source_thumb: Option<image::DynamicImage>,
    texture_handle: Option<TextureHandle>,
    tex_size: Option<[usize; 2]>,
    adaptive_accent: Color32,
}

impl Default for AmbientBlurCache {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbientBlurCache {
    pub fn new() -> Self {
        Self {
            current_key: None,
            blur_intensity: FullscreenBlurIntensity::Medium,
            source_thumb: None,
            texture_handle: None,
            tex_size: None,
            adaptive_accent: FROSTED_ICE_SLATE,
        }
    }

    pub fn adaptive_accent(&self) -> Color32 {
        self.adaptive_accent
    }

    pub fn get_or_build(
        &mut self,
        ctx: &Context,
        track_key: &str,
        raw_image_bytes: Option<&[u8]>,
    ) -> Option<TextureId> {
        self.get_or_build_with_blur(
            ctx,
            track_key,
            raw_image_bytes,
            FullscreenBlurIntensity::Medium,
        )
    }

    /// Generates a 192x192 blurred background texture and extracts its adaptive accent on track
    /// change, re-blurring immediately when `intensity` changes without re-reading disk bytes.
    pub fn get_or_build_with_blur(
        &mut self,
        ctx: &Context,
        track_key: &str,
        raw_image_bytes: Option<&[u8]>,
        intensity: FullscreenBlurIntensity,
    ) -> Option<TextureId> {
        let is_same_track = self.current_key.as_deref() == Some(track_key);
        let has_texture = self.texture_handle.is_some();

        if is_same_track && self.blur_intensity == intensity && (has_texture || raw_image_bytes.is_none()) {
            return self.texture_handle.as_ref().map(|t| t.id());
        }

        if !is_same_track || (self.source_thumb.is_none() && raw_image_bytes.is_some()) {
            self.current_key = Some(track_key.to_string());
            self.source_thumb = None;
            self.texture_handle = None;
            self.tex_size = None;
            self.adaptive_accent = FROSTED_ICE_SLATE;

            if let Some(bytes) = raw_image_bytes {
                if let Ok(dyn_img) = image::load_from_memory(bytes) {
                    let sharp = dyn_img.thumbnail_exact(48, 48).to_rgba8();
                    self.adaptive_accent = extract_adaptive_accent_from_rgba(sharp.as_raw());
                    // 192x192 working size preserves recognizable cover silhouettes & color zones
                    self.source_thumb = Some(dyn_img.thumbnail(192, 192));
                }
            }
        }

        self.blur_intensity = intensity;
        if let Some(ref thumb) = self.source_thumb {
            let blurred = thumb.blur(intensity.sigma());
            let rgba = blurred.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let handle = ctx.load_texture("ambient_blur_art", color_image, TextureOptions::LINEAR);
            self.tex_size = Some(size);
            self.texture_handle = Some(handle);
        } else {
            self.texture_handle = None;
            self.tex_size = None;
        }

        self.texture_handle.as_ref().map(|t| t.id())
    }

    /// Paints the blurred background stretched to fill `rect` with a dark readability scrim (or smooth dark gradient fallback if no cover art).
    pub fn paint_background(
        &self,
        painter: &Painter,
        rect: Rect,
        texture_id: Option<TextureId>,
    ) {
        self.paint_background_with_mode(
            painter,
            rect,
            texture_id,
            FullscreenBackground::BlurredCover,
            self.adaptive_accent,
            1.0,
        );
    }

    /// Paints the Fullscreen background using the selected `FullscreenBackground` mode and adaptive accent.
    pub fn paint_background_with_mode(
        &self,
        painter: &Painter,
        rect: Rect,
        texture_id: Option<TextureId>,
        mode: FullscreenBackground,
        accent: Color32,
        fade_alpha: f32,
    ) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }

        match mode {
            FullscreenBackground::SolidDark => {
                painter.rect_filled(rect, egui::Rounding::ZERO, Color32::from_rgb(10, 12, 16));
            }
            FullscreenBackground::AmbientGradient => {
                let top = Color32::from_rgb(
                    (10.0 + accent.r() as f32 * 0.16) as u8,
                    (14.0 + accent.g() as f32 * 0.16) as u8,
                    (20.0 + accent.b() as f32 * 0.16) as u8,
                );
                let bottom = Color32::from_rgb(8, 10, 14);
                paint_vertical_gradient(painter, rect, top, bottom);
            }
            FullscreenBackground::BlurredCover => {
                if let Some(id) = texture_id {
                    let uv = match self.tex_size {
                        Some([tw, th]) if tw > 0 && th > 0 => {
                            cover_crop_uv(rect.size(), egui::vec2(tw as f32, th as f32))
                        }
                        _ => Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    };
                    let mut mesh = egui::Mesh::with_texture(id);
                    mesh.add_rect_with_uv(rect, uv, Color32::WHITE);
                    painter.add(egui::Shape::mesh(mesh));

                    // Balanced readability scrim (rgba(10, 14, 20, 0.34)) + soft edge vignette
                    painter.rect_filled(
                        rect,
                        egui::Rounding::ZERO,
                        Color32::from_rgba_unmultiplied(10, 14, 20, 87),
                    );
                    paint_edge_vignette(painter, rect, Color32::from_rgba_unmultiplied(6, 9, 14, 110));
                } else {
                    let top = Color32::from_rgb(18, 22, 30);
                    let bottom = Color32::from_rgb(8, 10, 14);
                    paint_vertical_gradient(painter, rect, top, bottom);
                }
            }
        }

        let fade = fade_alpha.clamp(0.0, 1.0);
        if fade < 0.999 {
            let overlay_alpha = ((1.0 - fade) * 180.0).round() as u8;
            painter.rect_filled(
                rect,
                egui::Rounding::ZERO,
                Color32::from_rgba_unmultiplied(8, 10, 14, overlay_alpha),
            );
        }
    }
}

fn cover_crop_uv(viewport: egui::Vec2, tex: egui::Vec2) -> Rect {
    if viewport.x <= 0.0 || viewport.y <= 0.0 || tex.x <= 0.0 || tex.y <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let vp_aspect = viewport.x / viewport.y;
    let tex_aspect = tex.x / tex.y;
    if (vp_aspect - tex_aspect).abs() < 1e-4 {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    } else if vp_aspect > tex_aspect {
        let h = (tex_aspect / vp_aspect).clamp(0.05, 1.0);
        let y0 = (1.0 - h) * 0.5;
        Rect::from_min_max(egui::pos2(0.0, y0), egui::pos2(1.0, y0 + h))
    } else {
        let w = (vp_aspect / tex_aspect).clamp(0.05, 1.0);
        let x0 = (1.0 - w) * 0.5;
        Rect::from_min_max(egui::pos2(x0, 0.0), egui::pos2(x0 + w, 1.0))
    }
}

fn paint_edge_vignette(painter: &Painter, rect: Rect, edge_color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.add_triangle(4, 0, 1);
    mesh.add_triangle(4, 1, 2);
    mesh.add_triangle(4, 2, 3);
    mesh.add_triangle(4, 3, 0);
    for pos in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: edge_color,
        });
    }
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.center(),
        uv: egui::epaint::WHITE_UV,
        color: Color32::TRANSPARENT,
    });
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_vertical_gradient(painter: &Painter, rect: Rect, top_color: Color32, bottom_color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_top(),
        uv: egui::epaint::WHITE_UV,
        color: top_color,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_top(),
        uv: egui::epaint::WHITE_UV,
        color: top_color,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_bottom(),
        uv: egui::epaint::WHITE_UV,
        color: bottom_color,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_bottom(),
        uv: egui::epaint::WHITE_UV,
        color: bottom_color,
    });
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, LayerId, Rect};

    #[test]
    fn test_ambient_blur_cache_creation() {
        let cache = AmbientBlurCache::new();
        assert!(cache.current_key.is_none());
        assert!(cache.texture_handle.is_none());

        let default_cache = AmbientBlurCache::default();
        assert!(default_cache.current_key.is_none());
        assert!(default_cache.texture_handle.is_none());
    }

    #[test]
    fn test_ambient_blur_cache_key_matching_and_fallback() {
        let ctx = Context::default();
        let mut cache = AmbientBlurCache::new();

        // 1. None bytes yields None texture id
        let tex_id = cache.get_or_build(&ctx, "track_1", None);
        assert!(tex_id.is_none());
        assert_eq!(cache.current_key.as_deref(), Some("track_1"));

        // Same track key with None bytes should stay None without error
        let tex_id2 = cache.get_or_build(&ctx, "track_1", None);
        assert!(tex_id2.is_none());

        // 2. Corrupt bytes yields None gracefully without panicking
        let corrupt = [0xde, 0xad, 0xbe, 0xef];
        let tex_id_corrupt = cache.get_or_build(&ctx, "track_2", Some(&corrupt));
        assert!(tex_id_corrupt.is_none());
        assert_eq!(cache.current_key.as_deref(), Some("track_2"));

        // 3. Valid image bytes should produce Some(TextureId)
        let mut img = image::RgbaImage::new(8, 8);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([180, 100, 240, 255]);
        }
        let mut png_bytes = Vec::new();
        let write_res = img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png);
        assert!(write_res.is_ok());

        let tex_id_valid = cache.get_or_build(&ctx, "track_3", Some(&png_bytes));
        assert!(tex_id_valid.is_some());
        assert_eq!(cache.current_key.as_deref(), Some("track_3"));

        // 4. Repeated call with same track_key & intensity returns cached texture ID
        let tex_id_cached = cache.get_or_build(&ctx, "track_3", Some(&png_bytes));
        assert_eq!(tex_id_cached, tex_id_valid);

        // 5. Changing blur intensity rebuilds cleanly without re-supplying raw bytes
        let tex_id_soft = cache.get_or_build_with_blur(
            &ctx,
            "track_3",
            None,
            FullscreenBlurIntensity::Soft,
        );
        assert!(tex_id_soft.is_some());
        assert_eq!(cache.blur_intensity, FullscreenBlurIntensity::Soft);
    }

    #[test]
    fn test_paint_background_render_paths() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
        let mut cache = AmbientBlurCache::new();

        // Test fallback gradient rendering (no texture id)
        cache.paint_background(&painter, rect, None);

        // Test with real texture
        let mut img = image::RgbaImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([100, 50, 150, 255]);
        }
        let mut png_bytes = Vec::new();
        let _ = img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png);
        let tex_id = cache.get_or_build(&ctx, "test_track", Some(&png_bytes));
        assert!(tex_id.is_some());

        cache.paint_background(&painter, rect, tex_id);

        // Test zero-dimension rect boundary condition (should gracefully return early)
        let zero_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0));
        cache.paint_background(&painter, zero_rect, tex_id);
        cache.paint_background(&painter, zero_rect, None);
    }

    #[test]
    fn test_adaptive_accent_blue_cover_and_grayscale_fallback() {
        // Blue/cyan cover (like dark anime night scene with blue highlights) -> hue in cyan/blue, clamped L/S
        let mut blue_img = image::RgbaImage::new(16, 16);
        for (y, x, pixel) in blue_img.enumerate_pixels_mut() {
            if y < 9 && x > 2 {
                *pixel = image::Rgba([45, 165, 228, 255]); // Vibrant cyan-blue sky
            } else {
                *pixel = image::Rgba([14, 18, 26, 255]); // Dark shadow
            }
        }
        let accent = extract_adaptive_accent_from_rgba(blue_img.as_raw());
        let (h, s, l) = rgb_to_hsl(accent);
        assert!(
            (180.0..=230.0).contains(&h),
            "expected cyan-blue hue, got {h} ({accent:?})"
        );
        assert!((0.57..=0.69).contains(&l), "lightness out of range: {l}");
        assert!((0.34..=0.79).contains(&s), "saturation out of range: {s}");

        // Monochrome / grayscale cover falls back to neutral FROSTED_ICE_SLATE (never static red)
        let mut gray_img = image::RgbaImage::new(8, 8);
        for px in gray_img.pixels_mut() {
            *px = image::Rgba([92, 92, 92, 255]);
        }
        assert_eq!(extract_adaptive_accent_from_rgba(gray_img.as_raw()), FROSTED_ICE_SLATE);
        assert_eq!(extract_adaptive_accent_from_bytes(None), FROSTED_ICE_SLATE);
    }
}
