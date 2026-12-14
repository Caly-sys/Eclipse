# Eclipse Reference Plugins (Waves 2 – 4)

Copy any folder from `examples/plugins/` into your Eclipse plugins directory (accessible via **Settings -> Plugins -> Open Folder**) and click **Reload**.

## Available Templates

- `lyrics-template/` — Lyrics provider (`capabilities = ["lyrics"]`) demonstrating `fetch_lyrics(track)` and `eclipse.http.request`.
- `lastfm-scrobbler/` — Last.fm Now Playing and Scrobble plugin (`capabilities = ["scrobble"]`) demonstrating `on_track_start(track)`, `on_scrobble(track)`, `[settings.*]` secrets, and `eclipse.crypto.md5`.
- `musicbrainz-tagger/` — MusicBrainz WS/2 metadata & Cover Art Archive lookup (`capabilities = ["metadata"]`) demonstrating `identify_track(track)` triggered from a track's right-click menu (**Identify Metadata (Plugins)**).
- `aurora-visualizer/` — Custom GPU fragment shader visualizer (`kind = "visualizer"`, `entry = "shader.glsl"`) with audio-reactive aurora ribbons driven by `u_bass`, `u_spectrum`, and `u_accent`.
- `discord-rpc/` — Discord Rich Presence plugin (`capabilities = ["presence"]`) declaring `[permissions] discord_rpc = true`, `[settings]` (`client_id`, `show_timestamps`, `clear_on_pause`), `on_presence_update(state)`, and `on_presence_clear()`.
- `warm-vinyl-dsp/` — Declarative audio DSP chain (`kind = "dsp"`, `entry = "dsp.toml"`) combining analog low-shelf warmth, gentle high-shelf roll-off, soft tape saturation, and stereo width with live real-time sliders.
- `native-dsp-sdk/` — Minimal native C-ABI (`eclipse_dsp_v1`) DSP reference SDK (`eclipse_dsp_v1.h`, `plugin.toml`, standalone `lib.rs` `cdylib`).

## Sandbox & Lua Host API Summary

Lua plugins run in a sandboxed Lua 5.4 VM (`table`, `string`, `math`, `utf8` only — `io`, `os`, `package`, `debug`, `require`, `dofile`, `loadfile` are disabled) with a 5-second per-hook timeout and 16 MiB memory cap.

Exposed under global `eclipse`:
- `eclipse.http.request({ method, url, headers, body }) -> { status, body, headers }` (HTTPS only; host must match `[permissions].http_hosts`)
- `eclipse.json.decode(str)` / `eclipse.json.encode(val)`
- `eclipse.crypto.md5(str)`
- `eclipse.config.get(key)`
- `eclipse.log(level, msg)`
- `eclipse.discord.connect(client_id)` / `eclipse.discord.set_activity(tbl)` / `eclipse.discord.clear_activity()` (requires `[permissions] discord_rpc = true`)

## Custom Visualizer Shader Uniforms (GLSL / `glow`)

Fragment shaders (`kind = "visualizer"`, `entry = "shader.glsl"`) receive `in vec2 v_uv;` (`0.0..1.0`) and write `out vec4 frag_color;`. Standardized uniforms uploaded every active frame:
- `uniform float u_time;` — elapsed time in seconds
- `uniform vec2 u_resolution;` — viewport pixel dimensions
- `uniform float u_bass;`, `uniform float u_mid;`, `uniform float u_treble;`, `uniform float u_energy;` — smoothed frequency band averages (`0.0..=1.0`)
- `uniform float u_spectrum[64];` — 64 normalized FFT frequency bins (`0.0..=1.0`)
- `uniform vec3 u_accent;` — active Eclipse theme accent color (`0.0..=1.0` RGB)
- `uniform float u_is_playing;` — `1.0` while playing, `0.0` when paused

## Audio DSP Plugins (`kind = "dsp"`)

Eclipse's signal chain order:
`DeckTrack (decode / ReplayGain / linear resample) -> SpeedPitchProcessor -> MixerInner (crossfade) -> PluginDspBridge (Wave 4 DSP + NaN/Inf sanitization + [-2.0, 2.0] soft safety clamp) -> TapSource / WASAPI Output`

### Declarative Stage Schema (`dsp.toml`)
Define one or more `[[stage]]` blocks:
- `stage = "biquad"` — `type = "peaking" | "lowshelf" | "highshelf" | "lowpass" | "highpass"`, `freq`, `q` (default `0.707`), `gain_db` (default `0.0`), optional `param = "<setting_key>"`
- `stage = "stereo_width"` — `width` (`0.0..=2.0`, default `1.0`), optional `param`
- `stage = "saturator"` — `drive` (`0.0..=10.0`, default `1.0`), `mix` (`0.0..=1.0`, default `1.0`), optional `param`
- `stage = "gain"` — `gain_db` (`-36.0..=24.0`, default `0.0`), optional `param`

### Native C-ABI Contract (`eclipse_dsp_v1`)
Native `.dll` / `.so` / `.dylib` libraries MUST declare `[permissions] native_code = true` in `plugin.toml` and require explicit user trust approval (verified by SHA-256) before loading. Libraries export `eclipse_dsp_v1_descriptor()` returning an `EclipseDspV1Descriptor` (`abi_version = 1`, `param_count <= 32`, non-null `create`, `destroy`, `reset`, `set_param`, `process_interleaved`). Numeric `[settings.<key>]` entries map deterministically to parameter indices `0..param_count` in sorted key order.
