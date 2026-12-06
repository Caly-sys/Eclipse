## Eclipse v1.2.9 — UI Rework "again"

### Token-Driven Theme Engine & Crimson Terminal CLI Mode
- **5 Built-In Presets**: Added semantic theme tokens powering **Eclipse Dark**, **Crimson Terminal** (dual-mode wireframe/terminal theme), **Obsidian Mono**, **Gruvbox Warm**, and **Nord Frost**, plus custom user `.toml` themes in `%APPDATA%\Eclipse\themes\`.
- **Instant CLI Mode <-> Full UI Toggling**: Switch seamlessly via **Enable Eclipse**, titlebar **Back**, or `Ctrl + Shift + T`, with interactive CLI commands (`help`, `playlist`, `queue`, `offset`, `clear`, playback controls).
- **CLI Wallpaper, Overlay & Live Palette Controls**: Full-canvas background wallpaper with adjustable dim scrim, optional corner PNG overlay, terminal color overrides, and live quick settings popover.

### Word-by-Word Lyrics Engine Across Every View
- **Unified Timed Lyrics Renderer**: Word-by-word `LayoutJob` highlighting (supporting Enhanced LRC word tags and 60 FPS word timing sweep with smooth clock interpolation) now powers **CLI Mode**, **Now Playing**, and **Fullscreen (`F11`)**.
- **Sync Offsets & Customizable Colors**: Added global + per-track lyrics timing offset controls (`Earlier (+)` / `Later (-)`), customizable active/upcoming/inactive lyric colors, `...` instrumental gap indicators, and clean scrim readability without highlight boxes behind lines.

### UI Audit Fixes (All 5 P0 & 9 P1 Findings)
- **Navigation & Interaction**: Stopped selectable labels from swallowing sidebar clicks and track-row right-clicks; scoped track-table scroll IDs per view/playlist; fixed Right Inspector tab hit-testing and mute slider visual feedback.
- **Crimson Terminal & Layout Polish**: Fixed active track contrast in track tables, upside-down CLI output panel layout, Right Inspector & bottom bar horizontal overflow on wide CJK titles, Albums CJK card border overflow, reversed shortcut keycaps (`Ctrl + Right`), `"E C L I P S E"` titlebar/home wordmark typo, CLI popover clipping, clipped playlist hero glow, and invisible slider rails / OFF toggle capsules.
- **Library & Metadata Consistency**: Migrated legacy `history(ts)` schemas so **Recently Played** populates newest-first on playback, and unified audio quality badges across Player Bar, Right Inspector, Now Playing, and Fullscreen.
