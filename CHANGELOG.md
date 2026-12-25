# Changelog

All notable changes to Eclipse are documented in this file.

## [v1.5.4] - 2026-12-25

### Added
- **Theme-Aware Subtle ASCII Visual Overlay Mode**: Added an optional `Subtle` ASCII mode (under **Settings -> Appearance**) with theme-derived polarity palettes across dark, light, OLED, tinted, and adaptive cover-art themes, featuring a full-canvas dot grid, corner brackets, stationary polar reticles, indexed section headers, stepped bottom erosion seam divider, active-row 3-column mini meters, and folder tree guides.
- **Axis-Aligned Living Bayer-Dithered Solar Eclipse**: Added a live-morphing 3-tone `8x8` Bayer-dithered solar corona on Home with interfering angular harmonics, outward radial plasma ripple, subtle breathing, smooth `dt`-normalized cursor hover flare, real-FFT bass swell, and throttled CPU/GPU updates with zero tray or minimized repaint spin.
- **Pixel-Snapped 1px Dot-Matrix Spectrum**: Replaced the ASCII text spectrum on Home and Now Playing with a crisp 1px physical-pixel dot-matrix spectrum driven strictly by real FFT audio bands.
- **Bundled `yt-dlp` & FFmpeg Installer Packaging**: Updated the Windows Velopack installer and build scripts (`scripts/fetch-bundled-tools.ps1`, `scripts/build-installer.ps1`) to bundle `yt-dlp.exe`, `ffmpeg.exe`, and `ffprobe.exe` with local tool resolution out of the box.

### Changed
- **Cleaner Library & Tab Headers**: Removed redundant smart-playlist rule chips and tab eyebrow labels, and refined cover corner brackets and Now Playing framing for tighter visual hierarchy.

## [v1.5.3] - 2026-12-24

### Added
- **LRCLIB Search Fallback & Manual Lyrics Picker**: Added search-based LRCLIB candidate fallback, deterministic ranking, and an in-app manual candidate picker with viewport-clipped rows.
- **Studio-Version Scoring & Manual Version Switcher**: Added deterministic studio-version candidate ranking for stream playback/downloads plus a manual version switcher in the UI.
- **Optional `cookies.txt` Support for `yt-dlp`**: Added an optional `ytdlp_cookies_path` setting (Settings -> Streaming -> Downloads) with `Active` / `Missing` / `Not set` status, `.txt` file picker, Clear, and one-click detected file selection.

### Fixed
- **Explore Hover Oscillation & Download Button Clicks**: Switched `render_stream_track_list` and `render_imported_track_table` hover detection from `row_resp.hovered()` to `ui.rect_contains_pointer(row_rect)` with stable button IDs so hover-only Download and `+` buttons no longer flicker or unmount mid-click, removed the oversized full-row tooltip covering the track below, and paused Hero Banner rotation while hovering its buttons.
- **YouTube Bot-Check Handling, Queue Pacing & Download Errors**: Captured `yt-dlp` stderr with ANSI stripping and actionable YouTube bot-check detection (straight and curly apostrophes), serialized background downloads (`MAX_CONCURRENT_DOWNLOADS = 1`) with an interruptible 1.75s inter-download pause and `--sleep-requests 1`, paused remaining **Retry Failed** items on bot checks, hardened M4A fallback args (`bestaudio[ext=m4a]/bestaudio`), and consolidated duplicate hover tooltips on failed download cards into a single click-to-copy tooltip showing the full error line.

## [v1.5.2] - 2026-12-23

### Fixed
- **Black Screen on Close-to-Tray (`X` / `Alt+F4`)**: Captured the real Win32 `MAIN_HWND` directly from `eframe`'s `window_handle()` (`raw_window_handle`), exited fullscreen cleanly before calling main-thread `ShowWindow(SW_HIDE)`, verified `IsWindowVisible(hwnd) == 0` before skipping UI painting, and hid immediately on real exit (`close_to_tray: false` or tray Exit) before bounded cleanup.
- **Mid-Track Hi-Res Audio Contention**: Refactored `ContinuousMixerSource::next()` to pull 128-frame stereo blocks via `try_lock()` (emitting a brief silence slice on contention instead of blocking the real-time callback), applied `try_lock()` in WASAPI Exclusive mode, and moved `DeckTrack` prebuffering and file-handle drops outside the mixer mutex.
- **Fullscreen Lyrics & Repaint Spin**: Bounded remote artwork probing in Fullscreen (`FullscreenArtProbeState`) so missing cover art never loops `fs::is_file()` or resets track-change fades, capped active playback / synced lyrics repaints to ~60 Hz (`16ms`) so Windows message pumping is never starved, and cached inactive lyric line heights to skip off-screen text shaping.
- **Stream Lock Resilience**: Replaced all non-test `RwLock::unwrap()` calls in `streams/playback.rs` and `streams/youtube.rs` with poison-safe `unwrap_or_else(|e| e.into_inner())`.

## [v1.5.1] - 2026-12-22

### Fixed
- **Win32 Tray Deadlock & Hidden-Window Repaint Spin**: Removed cross-thread `TrackPopupMenuEx` and synchronous `ShowWindow` calls on `MAIN_HWND`, routing tray menu and restore actions to the main UI thread (with non-blocking `ShowWindowAsync` wake), and added a low-overhead 5Hz hidden-in-tray fast path that skips UI layout/painting while minimized to the system tray.
- **Single-Instance & Hidden-Window Restore**: Added a Windows named mutex (`Local\EclipseMusicPlayer_SingleInstance_v1`), pre-bound local IPC listener, and hidden-window HWND discovery so relaunching Eclipse cleanly restores an existing tray-hidden instance without spawning duplicates.
- **UI-Thread Filesystem & SQLite Blocking**: Moved `relocate_missing_tracks`, `prune_missing_local_tracks`, and incremental path lookups off the UI thread onto the background scan worker, deduplicated repeated prune passes, added `PRAGMA busy_timeout = 5000`, and updated `LibraryWatcher` to debounce bursts and ignore non-audio sidecar/temp writes (`.lrc`, `.elrc`, `.tmp`, `.part`).
- **Audio Prequeue Retry Storm**: Guarded failed `prequeue_file_with_meta` paths so missing or unreadable upcoming tracks are attempted once rather than re-decoding synchronously every frame before track end.
- **Shutdown Hangs, WAL Checkpointing & PiP Resize Churn**: Bounded `StreamController::shutdown()` worker joins to 450ms, added a best-effort non-blocking SQLite WAL checkpoint on exit, and restricted PiP `ViewportCommand::InnerSize` / repaint wakeups to actual size or playback changes.

## [v1.5.0] - 2026-12-14

### Added
- **Plugin System (Waves 1-4)**: Fault-isolated `plugin.toml` Plugin Manager (`Settings -> Plugins`), hot-reloadable `theme.toml` community themes, sandboxed Lua 5.4 runtime (`mlua`) with SSRF-guarded HTTP allowlists and SQLite per-plugin settings (Lyrics providers, Last.fm scrobbling, MusicBrainz metadata tagger), hot-reloadable GLSL (`glow`) GPU shader visualizers, permission-gated Discord Rich Presence IPC, and lock-free Audio DSP plugins supporting both declarative `dsp.toml` chains and SHA-256 trust-gated `eclipse_dsp_v1` C-ABI native libraries.
- **Fullscreen Redesign & Liquid Glass UI**: Full-bleed blurred album cover background with adjustable blur intensity (`Soft`, `Medium`, `Deep`) and crossfade, cover-derived adaptive accent palette, translucent Liquid Glass controls with top-right corner hover auto-hide (`Esc`, `C`, `R` shortcuts), in-view `Config` popover with lyric sync offset controls, and smooth end-of-track `Up next` preview.

### Improved
- **Explore, Library & UI Polish**: Expanded Explore Artist pagination (`Top Tracks`, `All Songs`, `Albums`), unified top titlebar search bar, Spotify-inspired Playlist detail view, playlist cover-art isolation and Deezer metadata repair, and cleaned up legacy UI modules.

### Fixed
- Fixed borderless Windows window resizing and edge/corner cursor hit-testing across all edges and corners.
- Fixed CLI Mode `q` queue rendering so rows fill the available viewport from `1.` downward without horizontal slicing or clipping.

## [v1.4.1] - 2026-12-13

### Added
- **Titlebar Search Popover**: Clicking or focusing the top search bar opens a floating dropdown with persisted Recent Searches, instant local matches, debounced online Deezer results, keyboard navigation, and quick `+` queueing.
- **Saved Track Detection**: Explore, Search, Album, Artist, Playlist, and Spotify Import views now detect already-downloaded local tracks (`SAVED` badge, `Download Missing (M)` / `All Saved` smart batch buttons, duplicate-download guards, and explicit `Re-download` in the context menu).
- **Artist Discography & Top Track Pagination**: Removed the 25-track cap on Explore Artist pages (`limit=50` with `Load more tracks`) and added a paginated **Albums** tab sorted newest-first with release year/type metadata and `< Back` navigation.
- **Persistent Download Queue**: Active and historical `download_jobs` now persist in SQLite and resume automatically after closing or restarting Eclipse.

### Fixed
- Eliminated UI-thread freezes (`Not Responding`) during large batch downloads via non-blocking snapshots and debounced library refreshes, and replaced bright white download badges with dark theme tokens.
- Prevented right-aligned track durations on Explore and Artist rows from clipping past the viewport edge.

## [v1.4.0] - 2026-12-09

### Added
- **Explore Hub**: A zero-login streaming page built on Deezer's public catalog with Top Charts, genre filters, new releases, curated playlists, and track, album and artist search. Album, artist and playlist pages open with Play All, Shuffle, Save as Playlist and Download.
- **Persistent Match Cache**: Matches between a streamed track and its audio source are saved in SQLite, so replays start without searching again. Dead sources are re-matched automatically.
- **Next-Track Pre-Matching**: Audio is only resolved when you press play, and the next track in the chart or album is matched quietly in the background.

### Improved
- **Precision Matcher**: Candidates are ranked by duration (within 5 seconds is preferred, more than 15 seconds off is penalized), official audio and Topic channels are favored, and live, cover, nightcore, slowed, sped-up and remix uploads are penalized unless the source title says so.
- **Editorial Explore Layout**: Full-width featured banner, frameless cover shelf, and a balanced two-column split with Top Tracks, Curated Playlists and New Releases on the left and Browse Genres and Top Artists on the right.
- **Import URL**: Spotify link import now lives inside Explore as the Import URL tab.

### Changed
- **YouTube Music view removed**: The YouTube Music sidebar page, its search, and the YouTube Data API key settings are gone. Streaming and downloads still use yt-dlp in the background.

### Fixed
- Explore covers keep a strict square aspect ratio, cards no longer render with white backgrounds, and scrolling no longer paints over the title bar.

## [v1.3.1] - 2026-12-08

### Added
- **WASAPI Exclusive & Live Device Picker**: Bit-perfect Windows WASAPI Exclusive output negotiation with clear fallback notices and live output device switching without restarting playback.
- **True Gapless & Equal-Power Crossfade**: Sample-accurate deck pre-queueing and equal-power crossfade transitions between tracks.
- **Non-Destructive Track Trim & A-B Loop**: Set per-track start/end trim bounds (`Trim Audio` modal and CLI `trim`), varispeed with WSOLA pitch lock, and custom A-B loop points.
- **Upgraded CLI Mode & Auto-Fullscreen**: Automatic fullscreen transition on entering CLI Mode with clean window restoration, stateful numbered list targeting (`pick <N>`, `play <N>`, `q next <N>`), real-time `Tab` autocomplete with CJK/space auto-quoting, `Up`/`Down` draft-preserving command history, and expanded library, device, seek, and lyrics controls.
- **Artist Profile Portraits & Album View Overhaul**: Strict verified artist portrait fetching (without album-cover fallback) and smart multi-artist collaboration splitting.

### Improved
- **Two-Tier Card Thumbnails**: Separate `128x128` row and `384x384` CatmullRom card thumbnail caches so Album and Playlist grids render sharp artwork with low VRAM usage.
- **Clean Album Grouping**: Excluded playlist folders and mixed playlists from creating fake albums while preferring `album_artist` per album group.
- **Interactive About Changelog**: Added an embedded, offline Overview / Changelog view directly inside the About card.

### Fixed
- Eliminated false disconnect auto-pauses and toggle snap-back when switching output devices or toggling WASAPI Exclusive.
- Fixed CLI bottom command bar gap above the player dock and Downloads popup list clipping on dense queues.

## [v1.3.0] - 2026-12-07

### Added
- **Built-In Lofty Track Tag & Cover Editor**: Edit track title, artist, and front cover art (`Keep`, `Replace`, or `Remove`) with safe reload when modifying the active track.
- **Custom Playlist Names & Cover Art**: Rename playlists and upload or clear custom playlist covers rendered in sidebar and hero headers.
- **Customizable Global Shortcuts**: Rebind all 17 shortcuts in Settings with click-to-capture and conflict resolution (`Swap`, `Reassign`, `Dismiss`).

### Improved
- **CLI Mode & Overlay PNG Controls**: Free-drag and corner-resize overlay artwork while Style -> Backdrop is open, contrast-aware buttons, and cleaner Style popover tabs.
- **LIFO Thumbnail Decoder**: Virtualized visible-row art scheduling and on-disk thumbnail caching.

## [v1.2.9] - 2026-12-06

### Improved
- Refined Bento card spacing, theme palette contrast tokens, and settings layout polish.

## [v1.2.8] - 2026-12-06

### Added
- **Dual-Mode Auto-Updater**: In-app Velopack and standalone GitHub release updates with SHA256 checksum verification.

## [v1.2.7] - 2026-12-06

### Fixed
- General stability, local database indexing, and UI layout bug fixes across library views.

## [v1.2.6] - 2026-12-05

### Added
- **Feishin Bento UI & Cached Romaji Lyrics**: Three-column desktop Bento layout, dynamic theme engine, offline Lindera IPADIC Hepburn Romaji sub-lines across Now Playing and Mini Player, and native Win32 rounded Mini Player frame.

### Fixed
- Resolved lyrics race conditions on rapid track skipping, hardened downloader mutexes, and guarded HTML entity unescaping.
