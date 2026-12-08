# Eclipse

**Music, in the dark.** A local-first music player for Windows, written in Rust, with a dark purple interface built on [egui](https://github.com/emilk/egui).

[![Release](https://img.shields.io/badge/release-v1.3.1-7c3aed?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases/tag/v1.3.1)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-3b82f6?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases)
[![Rust](https://img.shields.io/badge/rust-1.88%2B-ea580c?style=flat-square)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-MIT-10b981?style=flat-square)](LICENSE)

![Eclipse home screen](IMG/Eclipse.png)

## Features

### Playback
- Plays FLAC, MP3, WAV, Ogg Vorbis, AAC and ALAC (M4A), and AIFF
- Windows **WASAPI Exclusive** bit-perfect output mode and live output device switching without pausing playback
- True gapless deck-spliced playback, pause/resume fades, and equal-power crossfade on track transitions
- Variable playback speed (`0.5x`–`2.0x`) with WSOLA pitch lock, A-B loop points, and non-destructive per-track intro/outro trim
- ReplayGain from file tags (track or album)
- Shuffle that spreads out tracks by the same artist, repeat modes, "Play next" and "Add to queue", with session state restored on launch

### Library
- Browse by songs, albums, artists, genres or folders
- Clean album grouping isolated from playlist folders, multi-artist collaboration parsing & deduplication, strict verified artist profile portraits, and crisp two-tier (`128x128` row / `384x384` card) artwork caching
- Live folder watching and incremental startup scans for new, modified, or moved tracks
- Playlists, favorites and smart lists: Recently Played, Most Played, Recently Added, Never Played and Random Discovery
- Edit local track tags & embedded cover art directly (`Edit tags...`), and customize playlist names & cover images
- Search with `Ctrl + K`
- Missing genres can be looked up online after a scan (stored in SQLite by default; optional tag writing in Settings)

### Lyrics, visuals and CLI Mode
- Word-by-word synced lyrics from `.lrc` / Enhanced LRC files, embedded tags, or [LRCLIB](https://lrclib.net) shared across **Now Playing**, **Fullscreen (`F11`)**, and **CLI Mode**, with smooth 60 FPS word timing sweep, global + per-track sync offset controls, and customizable lyric colors; click a line to jump to it
- Offline Hepburn Romaji lines under Japanese lyrics (`lindera` IPADIC)
- Spectrum analyzer, scope and stereo meters for local files
- Fullscreen view (`F11`), floating mini-player, system tray, and embedded **About > Changelog** viewer
- Token-driven theme engine with 6 built-in presets (**Eclipse Dark**, **Crimson Terminal**, **Slate Blue Terminal**, **Obsidian Mono**, **Gruvbox Warm**, **Nord Frost**) and custom `.toml` themes in `%APPDATA%\Eclipse\themes\`
- Fullscreen **CLI Mode** (terminal themes & `Ctrl + Shift + T`): real-time `Tab` autocomplete with CJK/space auto-quoting, draft-preserving `Up`/`Down` history, stateful numbered list targeting (`pick <N>`, `play <N>`, `q next <N>`), expanded library/device/seek/DSP/lyrics commands, customizable wallpaper & freely draggable/resizable PNG overlay

### Online
- Import a public Spotify track, album or playlist link, with no Spotify account
- Match imported tracks against your local files, or save them as a playlist
- Stream unmatched tracks via local audio cache, or download them as M4A or MP3
- Search YouTube Music with your own API key

### Updates
- Built-in dual-mode auto-updater: Velopack delta updates when installed, or SHA-256-verified self-updates when run standalone

## Screenshots

| Now Playing & Audio Analyzer | Albums |
|:---:|:---:|
| ![Now Playing with synced lyrics and audio analyzer](IMG/Now-Playing.png) | ![Albums grid view](IMG/Albums.png) |
| **Playlist & Lyrics Inspector** | **CLI Mode (Crimson Terminal + Overlay)** |
| ![Playlist track table and synced lyrics inspector](IMG/Playlist.png) | ![CLI Mode with synced lyrics and overlay art](IMG/CLI-Main.png) |

### Themes

| Crimson Terminal | Obsidian Mono | Gruvbox Warm |
|:---:|:---:|:---:|
| ![Crimson Terminal theme](IMG/CLI-Home.png) | ![Obsidian Mono theme](IMG/Obsidian%20Mono.png) | ![Gruvbox Warm theme](IMG/Gruvbox%20Warm.png) |

## Install

Choose either distribution from [Releases](https://github.com/Caly-sys/Eclipse/releases):

- **Installer (recommended):** Download and run `Eclipse-win-Setup.exe` for desktop/Start Menu integration and automatic delta updates via Velopack.
- **Standalone (portable):** Download `Eclipse-windows-x86_64-standalone.exe`, place it in any writable folder, and run it. Built-in self-updates verify the download against `SHA256SUMS.txt` before swapping the executable.

The binary isn't code-signed, so Windows SmartScreen may warn you on first launch. Choose **More info**, then **Run anyway**.

Verify standalone downloads against the `SHA256SUMS.txt` checksum manifest attached to each GitHub Release.

### Optional: streaming and downloads

Both need [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [FFmpeg](https://ffmpeg.org) on your `PATH`. Local playback works without them.

```powershell
winget install yt-dlp Gyan.FFmpeg
```

## Getting started

1. Add your music folder in **Settings > Library**.
2. Click **Scan** in the top bar. Scan again after adding new files.
3. Double-click a track to play it.

### Keyboard shortcuts

All global shortcuts can be rebound, unbound, or reset to defaults in **Settings > Shortcuts**.

| Key | Action |
|---|---|
| `Space` | Play or pause |
| `←` / `→` | Seek 5 seconds |
| `↑` / `↓` | Volume up or down 5% |
| `M` | Mute |
| `S` | Shuffle |
| `R` | Repeat: off, all, one |
| `Ctrl + K` | Search |
| `F11` | Fullscreen on or off |
| `Ctrl + Shift + T` | Toggle CLI Mode in Crimson Terminal |
| `Esc` | Leave fullscreen |
| `Ctrl + Q` | Quit |

## Streaming and downloads

Paste a public Spotify link into the **Spotify** page and press **Import**. From there you can:

- **Play** or **Shuffle** the tracks
- **Find in my library** to use your local copies
- **Save as Playlist**
- **Download All** in your chosen format

Eclipse reads only track details from Spotify. Audio comes from YouTube: it is fetched with yt-dlp, cached (up to 500 MB) and played by Eclipse. Matches are automatic, so check that you got the version you expected.

> **About quality:** YouTube audio sources are lossy, so Eclipse downloads as M4A or MP3 without upscaling.

Downloads are saved to the `Downloads` subfolder of your first configured music folder in **Settings > Library** (falling back to your Windows `Music\Downloads` folder).

### YouTube API key (optional)

Imported Spotify tracks can be played and downloaded without a key. Searching YouTube Music and choosing alternative matches require a [YouTube Data API v3 key](https://developers.google.com/youtube/v3/getting-started). Add it in **Settings > Streaming** and click **Save**. It is stored in Windows Credential Manager. Google applies a daily quota to API use.

## Known issues

- Equalizer DSP, buffer size, and Smart LUFS measurement are hidden from Settings until their audio-thread hooks are implemented.
- Spotify playlist imports are limited to the first 100 tracks returned by public embed metadata.

## Your data

| Location | Contents |
|---|---|
| `%APPDATA%\Eclipse\settings.json` | Settings and saved queue state |
| `%APPDATA%\Eclipse\themes\` | Custom `.toml` themes |
| `%APPDATA%\Eclipse\library.db` | Tracks, playlists and play history |
| `%APPDATA%\Eclipse\playlist_covers\` | Custom playlist cover images |
| `%APPDATA%\Eclipse\lyrics_cache\` | Downloaded lyrics |
| `%APPDATA%\Eclipse\art_cache\` | Cover art |
| `%APPDATA%\Eclipse\stream_cache\` | Streamed audio |
| `%TEMP%\eclipse_art_cache\` | Temporary cover art |

To reset the app, close it and delete `%APPDATA%\Eclipse`. This removes your playlists and history. Your YouTube API key is stored separately; use **Clear** in **Settings > Streaming** to remove it.

> **Note:** When a track has no genre, Eclipse stores the fetched genre in SQLite by default; writing genre tags back into audio files on disk is opt-in under **Settings > Library**.

### Network use

Eclipse has no telemetry. It connects to these services for the features shown:

| Service | Used for |
|---|---|
| LRCLIB | Lyrics, when none are found locally |
| iTunes Search and Deezer | Missing genres and cover art |
| Spotify | Imported link details and cover art |
| YouTube and Google APIs | Search, matching, streaming and downloads |
| GitHub Releases | Update checks and downloads |

## Build from source

You need Windows, Git, [Rust](https://rustup.rs) 1.88 or newer (`x86_64-pc-windows-msvc`) and the Visual Studio C++ Build Tools with the Windows SDK.

```powershell
git clone https://github.com/Caly-sys/Eclipse.git
cd Eclipse
cargo build --release
.\target\release\eclipse.exe
```

## Project layout

```text
src/
├── main.rs      Entry point and window setup
├── config.rs    Settings
├── audio/       Playback engine, queue, decoder, visualizer
├── library/     SQLite database, scanner, folder watcher, metadata lookup
├── lyrics/      LRC parser and LRCLIB client
├── streams/     Spotify import, YouTube matching, downloads
├── updater.rs   Dual-mode auto-updater (Velopack + standalone)
└── ui/          egui views, CLI Mode, changelog, themes, mini-player, tray
```

## Contributing

Bug reports and pull requests are welcome. Before opening a pull request, please run:

```powershell
cargo fmt --check
cargo clippy --all-targets
cargo test
```

## Acknowledgements

Eclipse is an independent Rust reimplementation inspired by [Umbra](https://github.com/sadult/umbra), originally created by **Mersad Shahidi (@Bitologist)**. The original project inspired the interface design, music-player concept and overall aesthetic. The Rust implementation is developed independently and is not officially affiliated with the original author. Umbra is released under the MIT License.

## Disclaimer

Spotify is a trademark of Spotify AB. YouTube and Google are trademarks of Google LLC. Eclipse is an independent open-source project and is not affiliated with, endorsed by or sponsored by either company. Only download content you have the right to download, and follow each service's terms.

## License

[MIT](LICENSE). Dependency licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).