# Eclipse

Music, in the dark. Eclipse is a local-first music player for Windows, written in Rust, with a dark purple interface built on [egui](https://github.com/emilk/egui). Point it at your music folder and it stays out of the way.

[![Release](https://img.shields.io/badge/release-v1.5.0-7c3aed?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases/tag/v1.5.0)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-3b82f6?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases)
[![Rust](https://img.shields.io/badge/rust-1.88%2B-ea580c?style=flat-square)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-MIT-10b981?style=flat-square)](LICENSE)

![Eclipse home screen](IMG/Eclipse.png)

## What it does

### Playback

Eclipse plays FLAC, MP3, WAV, Ogg Vorbis, AAC and ALAC (M4A), and AIFF.

For audio nerds: there is a WASAPI Exclusive mode for bit-perfect output, and you can switch output devices mid-song without a pause. Gapless playback splices decks properly, and track changes can use pause/resume fades or an equal-power crossfade.

Speed runs from `0.5x` to `2.0x` with WSOLA pitch lock, so a slowed track keeps its key. You can set A-B loop points and trim a track's intro or outro without touching the file. ReplayGain is read from file tags (track or album).

Shuffle spreads out tracks by the same artist. Repeat modes, "Play next" and "Add to queue" work as you'd expect, and your session is restored when you relaunch.

### Library

Browse by songs, albums, artists, genres or folders. Albums are grouped cleanly and kept separate from playlist folders. Collaborations with several artists are parsed and deduplicated, and artist cards only show a verified artist photo, never a random album cover. Artwork is cached at two sizes (`128x128` for rows, `384x384` for cards) so scrolling stays smooth.

Eclipse watches your folders, so new, edited or moved tracks show up after an incremental scan at startup. You also get playlists, favorites, and smart lists: Recently Played, Most Played, Recently Added, Never Played and Random Discovery.

You can edit local tags and embedded cover art (`Edit tags...`) and give playlists their own names and cover images. `Ctrl + K` opens search. Missing genres are looked up online after a scan and stored in SQLite, with optional tag writing in Settings.

### Lyrics, visuals and CLI Mode

Lyrics come from `.lrc` or Enhanced LRC files, embedded tags, enabled plugins, or [LRCLIB](https://lrclib.net), and sync word by word with a smooth 60 FPS sweep. They appear in **Now Playing**, **Fullscreen** (`F11`) and **CLI Mode**. Click a line to jump to it, nudge the sync with a global or per-track offset, and recolor the lyrics. Japanese lyrics can show offline Hepburn Romaji underneath (`lindera` IPADIC).

**Fullscreen (`F11`)** features a blurred album-cover background (`Soft`/`Medium`/`Deep`), adaptive accent colors extracted from your track artwork, translucent Liquid Glass controls with top-right corner auto-hide, an in-view **`Config`** drawer (`C`), a `Romaji` toggle (`R`), and a smooth end-of-track **`Up next`** preview.

Local files get a spectrum analyzer, a scope and stereo meters. There is also a floating mini-player, a system tray icon and a changelog viewer under **About > Changelog**.

Themes are token-driven. Six come built in (Eclipse Dark, Crimson Terminal, Slate Blue Terminal, Obsidian Mono, Gruvbox Warm and Nord Frost), and you can add your own `.toml` themes in `%APPDATA%\Eclipse\themes\` or install community themes via plugins.

CLI Mode is a fullscreen terminal view, available on the terminal themes and via `Ctrl + Shift + T`. It has `Tab` autocomplete that handles CJK and quotes names with spaces for you, and `Up`/`Down` history that keeps your half-typed draft. Lists are numbered, so you can follow up with `pick <N>`, `play <N>` or `q next <N>`. Commands cover your library, output devices, seeking, DSP and lyrics. You can set a wallpaper and drag or resize a PNG overlay anywhere on screen.

### Plugin System

Eclipse includes a fault-isolated plugin system managed under **Settings > Plugins** (stored in `%APPDATA%\Eclipse\plugins\`), supporting 7 plugin types:

1. **Custom TOML Themes** (`kind = "theme"`) — hot-reloadable dark palette overrides inheriting missing tokens safely.
2. **Lyrics Providers** (`kind = "lua"`, `capabilities = ["lyrics"]`) — sandboxed Lua 5.4 script hooks with strict HTTPS host allowlists.
3. **Last.fm Scrobbling** (`kind = "lua"`, `capabilities = ["scrobble"]`) — Now Playing updates and threshold-accurate track scrobbling.
4. **MusicBrainz Metadata Tagger** (`kind = "lua"`, `capabilities = ["metadata"]`) — context-menu metadata & cover lookup writing tags cleanly via `lofty`.
5. **Custom GLSL Shader Visualizers** (`kind = "visualizer"`) — live hot-reloading OpenGL (`glow`) shaders driven by FFT spectrum bands and theme accent colors.
6. **Discord Rich Presence** (`kind = "lua"`, `capabilities = ["presence"]`) — native Discord IPC integration requiring explicit `[permissions] discord_rpc = true`.
7. **Lock-Free Audio DSP** (`kind = "dsp"`) — allocation-free audio-thread processing via hot-reloadable `dsp.toml` filter/FX chains or SHA-256 trust-gated `eclipse_dsp_v1` C-ABI native libraries.

See [`examples/plugins/README.md`](examples/plugins/README.md) for starter templates and manifest schemas.

### Explore and streaming

The **Explore** page browses Deezer charts, genres, new releases and curated playlists, and searches tracks, albums and artists. No account or login is needed. Eclipse only finds the audio on YouTube when you press play, then pre-matches the next track so the transition is quick.

You can also import a public Spotify track, album or playlist link from the **Import URL** tab. Match the tracks against your local files, save them as a playlist, stream them, or download them as M4A or MP3.

### Updates

Installed copies update through Velopack delta updates. Standalone copies update themselves and verify the download against a SHA-256 checksum first.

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

Grab one of these from [Releases](https://github.com/Caly-sys/Eclipse/releases):

- **Installer (recommended):** run `Eclipse-win-Setup.exe`. It adds a Start Menu entry and keeps itself updated through Velopack.
- **Standalone (portable):** download `Eclipse-windows-x86_64-standalone.exe`, drop it in any writable folder and run it. Self-updates are checked against `SHA256SUMS.txt` before the executable is swapped.

The binary isn't code-signed, so Windows SmartScreen may warn you on first launch. Choose **More info**, then **Run anyway**. You can also check a standalone download yourself against the `SHA256SUMS.txt` attached to each release.

### Optional: streaming and downloads

Streaming and downloads need [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [FFmpeg](https://ffmpeg.org) on your `PATH`. Local playback works without them.

```powershell
winget install yt-dlp Gyan.FFmpeg
```

## Getting started

1. Add your music folder in **Settings > Library**.
2. Click **Scan** in the top bar. Scan again whenever you add new files.
3. Double-click a track to play it.

### Keyboard shortcuts

Every global shortcut can be rebound, unbound or reset in **Settings > Shortcuts**.

| Key | Action |
|---|---|
| `Space` | Play or pause |
| `←` / `→` | Seek 5 seconds |
| `↑` / `↓` | Volume up or down 5% |
| `M` | Mute |
| `S` | Shuffle |
| `R` | Repeat: off, all, one (or toggle Romaji in Fullscreen lyrics) |
| `Ctrl + K` | Search |
| `F11` | Fullscreen on or off |
| `C` | Toggle Fullscreen `Config` drawer (when in Fullscreen) |
| `Ctrl + Shift + T` | Toggle CLI Mode in Crimson Terminal |
| `Esc` | Close Fullscreen `Config` drawer or leave fullscreen |
| `Ctrl + Q` | Quit |

## Streaming and downloads

Open **Explore** and pick a chart, a genre or a search result, or open the **Import URL** tab and paste a public Spotify link, then press **Import**. From an imported list you can:

- Play or shuffle the tracks
- Use **Find in my library** to swap in your local copies
- Save the list as a playlist
- Download everything in your chosen format

Eclipse reads only track details from Spotify and Deezer. The audio comes from YouTube: yt-dlp fetches it, Eclipse caches it (up to 500 MB) and plays it. Matches are automatic, so check that you got the version you expected.

YouTube audio is lossy, so downloads are M4A or MP3 and Eclipse doesn't upscale them.

Downloads go to the `Downloads` subfolder of the first music folder in **Settings > Library**. If none is set, they fall back to your Windows `Music\Downloads` folder.

## Known issues

- Equalizer DSP, buffer size and Smart LUFS measurement are hidden from Settings until their audio-thread hooks are implemented.
- Spotify playlist imports stop at the first 100 tracks that the public embed metadata returns.

## Your data

| Location | Contents |
|---|---|
| `%APPDATA%\Eclipse\settings.json` | Settings and saved queue state |
| `%APPDATA%\Eclipse\themes\` | Custom `.toml` themes |
| `%APPDATA%\Eclipse\plugins\` | Installed plugins (`plugin.toml`, Lua scripts, GLSL shaders, DSP chains) |
| `%APPDATA%\Eclipse\library.db` | Tracks, playlists and play history |
| `%APPDATA%\Eclipse\playlist_covers\` | Custom playlist cover images |
| `%APPDATA%\Eclipse\lyrics_cache\` | Downloaded lyrics |
| `%APPDATA%\Eclipse\art_cache\` | Cover art |
| `%APPDATA%\Eclipse\stream_cache\` | Streamed audio |
| `%TEMP%\eclipse_art_cache\` | Temporary cover art |

To reset the app, close it and delete `%APPDATA%\Eclipse`. That removes your playlists and history.

When a track has no genre, Eclipse stores the fetched genre in SQLite. Writing genre tags back into your audio files is opt-in under **Settings > Library**.

### Network use

Eclipse has no telemetry. It connects to these services, and only for the features listed:

| Service | Used for |
|---|---|
| LRCLIB | Lyrics, when none are found locally |
| iTunes Search and Deezer | Missing genres and cover art |
| Spotify | Imported link details and cover art |
| YouTube | Finding and streaming audio for tracks you play or download |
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
├── plugins/     Fault-isolated plugin manager, Lua 5.4 runtime, Discord IPC, DSP/shader loaders
├── streams/     Deezer catalog, Spotify import, track matching, downloads
├── updater.rs   Dual-mode auto-updater (Velopack + standalone)
└── ui/          egui views, CLI Mode, changelog, themes, mini-player, tray
```

## Contributing

Bug reports and pull requests are welcome. Before you open a pull request, please run:

```powershell
cargo fmt --check
cargo clippy --all-targets
cargo test
```

## Acknowledgements

Eclipse is an independent Rust reimplementation inspired by [Umbra](https://github.com/sadult/umbra), created by Mersad Shahidi (@Bitologist). Umbra gave Eclipse its interface design, its music-player concept and its overall look. The Rust code is developed independently and is not officially affiliated with the original author. Umbra is released under the MIT License.

## Disclaimer

Spotify is a trademark of Spotify AB. YouTube and Google are trademarks of Google LLC. Eclipse is an independent open-source project and is not affiliated with, endorsed by or sponsored by either company. Only download content you have the right to download, and follow each service's terms.

## License

[MIT](LICENSE). Dependency licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
