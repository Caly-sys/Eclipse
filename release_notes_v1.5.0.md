## Eclipse v1.5.0

### Plugin System (Waves 1-4)
- **Plugin Manager & Custom Themes**: Fault-isolated `plugin.toml` loader in `Settings -> Plugins` with hot-reloadable `theme.toml` palettes that safely inherit omitted dark theme tokens.
- **Sandboxed Lua 5.4 Providers (`mlua`)**: Isolated VM runtime with SSRF-guarded HTTPS host allowlists, instruction/memory limits, and SQLite per-plugin configuration supporting custom **Lyrics** providers, **Last.fm** scrobbling, and **MusicBrainz** tag identification.
- **Custom Shader Visualizers & Discord RPC**: Hot-reloadable GLSL (`glow`) GPU shader visualizers driven by real-time FFT bands and theme accents, plus permission-gated native Discord Rich Presence IPC (`discord_rpc = true`).
- **Lock-Free Audio DSP Plugins**: Allocation-free audio-thread processing supporting hot-reloadable declarative `dsp.toml` filter/FX chains (`biquad`, `stereo_width`, `saturator`, `gain`) and SHA-256 trust-gated native C-ABI (`eclipse_dsp_v1`) libraries with non-finite sample auto-bypass and safety limiting.
- **Quick Start**: Copy any starter from [`examples/plugins/`](examples/plugins/README.md) (`warm-vinyl-dsp`, `aurora-visualizer`, `discord-rpc`, `lastfm-scrobbler`, `musicbrainz-tagger`, `lyrics-template`, `native-dsp-sdk`) into `%APPDATA%\Eclipse\plugins\`.

### Fullscreen Redesign & Liquid Glass UI
- **Blurred Cover Backdrop & Adaptive Palette**: Full-bleed downscaled cover background with `Soft`/`Medium`/`Deep` blur settings and dynamic accent colors derived directly from each track's album art (or frosted ice-slate on monochrome covers).
- **Liquid Glass Controls & Corner Auto-Hide**: Translucent specular top-right pills (`Romaji`, `Config`, `Exit Fullscreen (Esc)`) tuck away after a brief grace window and fade back on top-right corner hover, keeping `Esc`, `C`, and `R` keyboard shortcuts active at all times.
- **In-View `Config` Drawer & End-of-Track `Up next`**: Configure layout, clock, lyrics alignment, blur intensity, and synced lyrics timing offsets without leaving Fullscreen, while `Up next` glides in smoothly near the end of each track.

### Explore, Library & UI Polish
- **Explore, Library & Playlist Views**: Paginated Explore Artist tabs (`Top Tracks`, `All Songs`, `Albums`), unified top titlebar search popover, Spotify-inspired Playlist detail view, playlist cover-art isolation, Deezer metadata repair, and removal of dead legacy UI modules.

### Fixes
- Fixed borderless Windows window edge/corner resize cursor feedback and drag hit-testing across all edges and corners.
- Fixed CLI Mode `q` queue rendering so tracks display from `1.` downward across the available viewport without horizontal clipping.
