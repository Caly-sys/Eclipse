use eframe::glow::{self, HasContext};
use egui::{Color32, Rect, Ui};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

const MAX_SHADER_BYTES: usize = 256 * 1024;
const SPECTRUM_BINS: usize = 64;

const FULLSCREEN_VERTEX_SHADER: &str = r#"#version 330 core
out vec2 v_uv;
void main() {
    vec2 pos = vec2(
        float((gl_VertexID & 1) << 2) - 1.0,
        float((gl_VertexID & 2) << 1) - 1.0
    );
    v_uv = pos * 0.5 + 0.5;
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

const DEFAULT_FRAGMENT_PREAMBLE: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform float u_time;
uniform vec2 u_resolution;
uniform float u_bass;
uniform float u_mid;
uniform float u_treble;
uniform float u_energy;
uniform float u_spectrum[64];
uniform vec3 u_accent;
uniform float u_is_playing;
"#;

/// Standardized audio and theme uniforms uploaded to custom GLSL visualizers.
#[derive(Debug, Clone)]
pub struct VisualizerUniforms {
    pub u_time: f32,
    pub u_resolution: [f32; 2],
    pub u_bass: f32,
    pub u_mid: f32,
    pub u_treble: f32,
    pub u_energy: f32,
    pub u_spectrum: [f32; SPECTRUM_BINS],
    pub u_accent: [f32; 3],
    pub u_is_playing: f32,
}

fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn avg_slice(slice: &[f32]) -> f32 {
    if slice.is_empty() {
        return 0.0;
    }
    let sum: f32 = slice.iter().copied().sum();
    sanitize_unit(sum / slice.len() as f32)
}

/// Resamples Eclipse's smoothed FFT bands into 64 bins and derives clamped band uniforms.
pub fn compute_visualizer_uniforms(
    bands: &[f32],
    accent: Color32,
    time_secs: f32,
    resolution: [f32; 2],
    is_playing: bool,
) -> VisualizerUniforms {
    let mut u_spectrum = [0.0f32; SPECTRUM_BINS];
    if !bands.is_empty() {
        if bands.len() == 1 {
            let val = sanitize_unit(bands[0]);
            u_spectrum.fill(val);
        } else {
            let max_src = (bands.len() - 1) as f32;
            let max_dst = (SPECTRUM_BINS - 1) as f32;
            for (i, bin) in u_spectrum.iter_mut().enumerate() {
                let pos = (i as f32 / max_dst) * max_src;
                let lo = (pos.floor() as usize).min(bands.len() - 1);
                let hi = (lo + 1).min(bands.len() - 1);
                let frac = pos - lo as f32;
                let v0 = sanitize_unit(bands[lo]);
                let v1 = sanitize_unit(bands[hi]);
                *bin = sanitize_unit(v0 + (v1 - v0) * frac);
            }
        }
    }

    let u_bass = avg_slice(&u_spectrum[0..10]);
    let u_mid = avg_slice(&u_spectrum[10..34]);
    let u_treble = avg_slice(&u_spectrum[34..SPECTRUM_BINS]);
    let u_energy = sanitize_unit(0.4 * u_bass + 0.35 * u_mid + 0.25 * u_treble);

    VisualizerUniforms {
        u_time: if time_secs.is_finite() { time_secs } else { 0.0 },
        u_resolution: [resolution[0].max(1.0), resolution[1].max(1.0)],
        u_bass,
        u_mid,
        u_treble,
        u_energy,
        u_spectrum,
        u_accent: [
            accent.r() as f32 / 255.0,
            accent.g() as f32 / 255.0,
            accent.b() as f32 / 255.0,
        ],
        u_is_playing: if is_playing { 1.0 } else { 0.0 },
    }
}

/// Loads and validates a GLSL shader file from disk.
pub fn load_visualizer_shader_from_path(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Failed to read shader '{}': {e}", path.display()))?;
    if meta.len() as usize > MAX_SHADER_BYTES {
        return Err(format!(
            "Visualizer shader '{}' exceeds {} KB limit",
            path.display(),
            MAX_SHADER_BYTES / 1024
        ));
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read shader '{}': {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Err(format!("Visualizer shader '{}' is empty", path.display()));
    }
    Ok(raw)
}

/// Prepends standard GLSL `#version 330 core` + uniform declarations if omitted.
pub fn prepare_fragment_shader_source(raw: &str) -> String {
    if raw.trim_start().starts_with("#version") {
        raw.to_string()
    } else {
        format!("{DEFAULT_FRAGMENT_PREAMBLE}\n{raw}")
    }
}

#[derive(Default)]
pub struct GlVisualizerRenderer {
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    compiled_key: Option<(String, u64)>,
    attempted_key: Option<(String, u64)>,
    failed_without_program: Option<String>,
    pending_error: Option<(String, u64, String)>,
}

// Safety: glow::Program and glow::VertexArray are opaque GL handles only accessed on the
// single eframe UI/GL render thread inside PaintCallback or on_exit.
unsafe impl Send for GlVisualizerRenderer {}

impl GlVisualizerRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_failed_without_fallback(&self, plugin_id: &str) -> bool {
        self.failed_without_program
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(plugin_id))
    }

    pub fn take_pending_error(&mut self) -> Option<(String, u64, String)> {
        self.pending_error.take()
    }

    pub fn clear_plugin_failure(&mut self, plugin_id: &str) {
        if self.has_failed_without_fallback(plugin_id) {
            self.failed_without_program = None;
        }
        if self
            .attempted_key
            .as_ref()
            .is_some_and(|(id, _)| id.eq_ignore_ascii_case(plugin_id))
        {
            self.attempted_key = None;
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            if let Some(prog) = self.program.take() {
                gl.delete_program(prog);
            }
            if let Some(vao) = self.vao.take() {
                gl.delete_vertex_array(vao);
            }
        }
        self.compiled_key = None;
        self.attempted_key = None;
    }

    fn ensure_program(&mut self, gl: &glow::Context, plugin_id: &str, revision: u64, raw_frag: &str) {
        if self.vao.is_none() {
            match unsafe { gl.create_vertex_array() } {
                Ok(vao) => self.vao = Some(vao),
                Err(err) => {
                    self.pending_error = Some((
                        plugin_id.to_string(),
                        revision,
                        format!("Failed to create GL vertex array: {err}"),
                    ));
                    return;
                }
            }
        }

        let target_key = (plugin_id.to_string(), revision);
        if self.attempted_key.as_ref() == Some(&target_key) {
            return;
        }
        self.attempted_key = Some(target_key.clone());

        let switching_plugin = self
            .compiled_key
            .as_ref()
            .is_some_and(|(id, _)| !id.eq_ignore_ascii_case(plugin_id));
        if switching_plugin {
            if let Some(old) = self.program.take() {
                unsafe { gl.delete_program(old) };
            }
            self.compiled_key = None;
            self.failed_without_program = None;
        }

        let frag_src = prepare_fragment_shader_source(raw_frag);
        match compile_program(gl, FULLSCREEN_VERTEX_SHADER, &frag_src) {
            Ok(new_prog) => {
                if let Some(old) = self.program.replace(new_prog) {
                    unsafe { gl.delete_program(old) };
                }
                self.compiled_key = Some(target_key);
                self.failed_without_program = None;
            }
            Err(err) => {
                if self.program.is_none() {
                    self.failed_without_program = Some(plugin_id.to_string());
                }
                self.pending_error = Some((plugin_id.to_string(), revision, err));
            }
        }
    }

    fn draw(&mut self, gl: &glow::Context, viewport: [i32; 4], plugin_id: &str, revision: u64, raw_frag: &str, uniforms: &VisualizerUniforms) {
        self.ensure_program(gl, plugin_id, revision, raw_frag);
        let (Some(program), Some(vao)) = (self.program, self.vao) else {
            return;
        };

        let [vp_left, vp_bottom, vp_w, vp_h] = viewport;
        let mut prev_vp = [0i32; 4];
        unsafe {
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
            gl.viewport(vp_left, vp_bottom, vp_w.max(1), vp_h.max(1));
            gl.use_program(Some(program));
            gl.bind_vertex_array(Some(vao));

            if let Some(loc) = gl.get_uniform_location(program, "u_time") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_time);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_resolution") {
                gl.uniform_2_f32(
                    Some(&loc),
                    vp_w.max(1) as f32,
                    vp_h.max(1) as f32,
                );
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_bass") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_bass);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_mid") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_mid);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_treble") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_treble);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_energy") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_energy);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_spectrum") {
                gl.uniform_1_f32_slice(Some(&loc), &uniforms.u_spectrum);
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_accent") {
                gl.uniform_3_f32(
                    Some(&loc),
                    uniforms.u_accent[0],
                    uniforms.u_accent[1],
                    uniforms.u_accent[2],
                );
            }
            if let Some(loc) = gl.get_uniform_location(program, "u_is_playing") {
                gl.uniform_1_f32(Some(&loc), uniforms.u_is_playing);
            }

            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
        }
    }
}

fn compile_shader(gl: &glow::Context, stage: u32, source: &str) -> Result<glow::Shader, String> {
    let shader = unsafe { gl.create_shader(stage) }
        .map_err(|e| format!("Failed to create GL shader: {e}"))?;
    unsafe {
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(format!("Shader compile error: {}", log.trim()));
        }
    }
    Ok(shader)
}

fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
) -> Result<glow::Program, String> {
    let vert = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
    let frag = match compile_shader(gl, glow::FRAGMENT_SHADER, frag_src) {
        Ok(s) => s,
        Err(err) => {
            unsafe { gl.delete_shader(vert) };
            return Err(err);
        }
    };

    let program = match unsafe { gl.create_program() } {
        Ok(p) => p,
        Err(err) => {
            unsafe {
                gl.delete_shader(vert);
                gl.delete_shader(frag);
            }
            return Err(format!("Failed to create GL program: {err}"));
        }
    };

    unsafe {
        gl.attach_shader(program, vert);
        gl.attach_shader(program, frag);
        gl.link_program(program);
        gl.delete_shader(vert);
        gl.delete_shader(frag);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Shader link error: {}", log.trim()));
        }
    }
    Ok(program)
}

/// Schedules a safe custom GLSL visualizer draw inside `rect` via `egui_glow`.
#[allow(clippy::too_many_arguments)]
pub fn paint_custom_visualizer(
    ui: &mut Ui,
    rect: Rect,
    plugin_id: String,
    revision: u64,
    shader_source: String,
    uniforms: VisualizerUniforms,
    renderer: Arc<Mutex<GlVisualizerRenderer>>,
) {
    let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
        let vp = info.viewport_in_pixels();
        if let Ok(mut guard) = renderer.lock() {
            guard.draw(
                painter.gl(),
                [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px],
                &plugin_id,
                revision,
                &shader_source,
                &uniforms,
            );
        }
    });
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(callback),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_visualizer_uniforms_clamps_and_resamples() {
        let bands = vec![1.5, 0.8, 0.4, f32::NAN, -0.3, 0.6, 0.2, 0.9];
        let u = compute_visualizer_uniforms(
            &bands,
            Color32::from_rgb(255, 128, 0),
            12.5,
            [320.0, 80.0],
            true,
        );
        assert_eq!(u.u_spectrum.len(), 64);
        assert!(u.u_spectrum.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!((0.0..=1.0).contains(&u.u_bass));
        assert!((0.0..=1.0).contains(&u.u_mid));
        assert!((0.0..=1.0).contains(&u.u_treble));
        assert!((0.0..=1.0).contains(&u.u_energy));
        assert!((u.u_accent[0] - 1.0).abs() < 0.01);
        assert!((u.u_is_playing - 1.0).abs() < f32::EPSILON);

        let empty = compute_visualizer_uniforms(&[], Color32::BLACK, 0.0, [0.0, 0.0], false);
        assert!(empty.u_spectrum.iter().all(|&v| v == 0.0));
        assert_eq!(empty.u_energy, 0.0);
        assert_eq!(empty.u_is_playing, 0.0);
        assert!(empty.u_resolution[0] >= 1.0 && empty.u_resolution[1] >= 1.0);
    }

    #[test]
    fn test_load_visualizer_shader_rejects_empty_and_prepends_preamble() {
        let dir = tempfile::TempDir::new().unwrap();
        let empty_path = dir.path().join("empty.glsl");
        fs::write(&empty_path, "   \n  ").unwrap();
        assert!(load_visualizer_shader_from_path(&empty_path).is_err());

        let valid_path = dir.path().join("ok.glsl");
        fs::write(&valid_path, "void main() { frag_color = vec4(1.0); }").unwrap();
        let src = load_visualizer_shader_from_path(&valid_path).unwrap();
        let prepared = prepare_fragment_shader_source(&src);
        assert!(prepared.starts_with("#version 330 core"));
        assert!(prepared.contains("u_spectrum[64]"));
    }
}
