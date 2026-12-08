# Changelog

All notable changes to Eclipse are documented in this file.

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
