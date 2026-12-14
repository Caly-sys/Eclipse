#version 330 core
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

float sample_spectrum(float x) {
    float idx = clamp(x, 0.0, 1.0) * 63.0;
    int i0 = int(floor(idx));
    int i1 = min(i0 + 1, 63);
    float frac = idx - float(i0);
    return mix(u_spectrum[i0], u_spectrum[i1], frac);
}

void main() {
    vec2 uv = v_uv;
    float spec = sample_spectrum(uv.x);
    float motion = mix(0.18, 1.0, u_is_playing);
    float t = u_time * (0.45 + 0.4 * u_energy) * motion;

    // Deep dark Eclipse surface canvas
    vec3 bg = vec3(0.045, 0.047, 0.068);

    // Three layered dark-themed aurora ribbons
    float w1 = 0.42 + 0.16 * sin(uv.x * 5.2 + t) + 0.22 * (spec - 0.3) * (0.4 + u_bass);
    float w2 = 0.56 + 0.14 * cos(uv.x * 7.8 - t * 1.25) + 0.16 * (spec - 0.25) * (0.4 + u_mid);
    float w3 = 0.30 + 0.11 * sin(uv.x * 11.4 + t * 1.7) + 0.12 * u_treble * spec;

    float d1 = exp(-abs(uv.y - w1) * (18.0 - 8.0 * u_bass));
    float d2 = exp(-abs(uv.y - w2) * (22.0 - 9.0 * u_mid));
    float d3 = exp(-abs(uv.y - w3) * (26.0 - 8.0 * u_treble));

    vec3 secondary = mix(u_accent.gbr, vec3(0.25, 0.72, 0.92), 0.45);
    vec3 ribbon = u_accent * (d1 * (0.55 + 0.75 * u_energy))
                + secondary * (d2 * (0.40 + 0.60 * spec))
                + mix(u_accent, vec3(0.95), 0.35) * (d3 * (0.20 + 0.45 * u_treble));

    // Subtle spectrum floor glow
    float floor_mask = smoothstep(spec * 0.72 + 0.05, 0.0, uv.y);
    vec3 col = bg + ribbon + u_accent * floor_mask * 0.18;

    // Soft vignette so edges blend cleanly into dark panel
    float edge_x = smoothstep(0.0, 0.06, uv.x) * smoothstep(1.0, 0.94, uv.x);
    col = mix(bg, col, 0.35 + 0.65 * edge_x);

    frag_color = vec4(clamp(col, 0.0, 1.0), 1.0);
}
