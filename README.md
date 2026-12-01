# Eclipse

**Music, in the dark.** A local-first music player for Windows, written in Rust, with a dark purple interface built on [egui](https://github.com/emilk/egui).

[![Release](https://img.shields.io/badge/release-v1.2.6-7c3aed?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases/tag/v1.2.6)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-3b82f6?style=flat-square)](https://github.com/Caly-sys/Eclipse/releases)
[![Rust](https://img.shields.io/badge/rust-1.88%2B-ea580c?style=flat-square)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-MIT-10b981?style=flat-square)](LICENSE)

![Eclipse home screen](IMG/ss1.png)

## Features

### Playback
- Plays FLAC, MP3, WAV, Ogg Vorbis, AAC and ALAC (M4A), and AIFF
- Gapless playback, pause and resume fades, and crossfade on manual track changes
- ReplayGain from file tags (track or album)
- Shuffle that spreads out tracks by the same artist, repeat modes, "Play next" and "Add to queue"
- Output device selection, and your last session restored on launch

### Library
- Browse by songs, albums, artists, genres or folders
- Playlists, favorites and smart lists: Recently Played, Most Played, Recently Added, Never Played and Random Discovery
- Search with `Ctrl + K`
- Missing genres are looked up online after a scan

### Lyrics and visuals
- Synced lyrics from `.lrc` files, embedded tags or [LRCLIB](https://lrclib.net); click a line to jump to it
- Romaji lines under Japanese lyrics
- Spectrum analyzer, scope and stereo meters for local files
- Fullscreen view (`F11`), floating mini-player and system tray
- Six themes (Eclipse, Obsidian, Ember, Verdant, Nebula, Glacier) with custom accent colors

### Online
- Import a public Spotify track, album or playlist link, with no Spotify account
- Match imported tracks against your local files, or save them as a playlist
- Stream unmatched tracks from YouTube, or download them as FLAC, MP3, Opus, M4A or WAV
- Search YouTube Music with your own API key

## Screenshots

| Now Playing | Fullscreen |
|:---:|:---:|
| ![Now Playing with lyrics and audio analyzer](IMG/ss4.png) | ![Fullscreen view with synced lyrics](IMG/ss6.png) |
| **Albums** | **Playlist** |
| ![Album grid](IMG/ss2.png) | ![Playlist track table](IMG/ss3.png) |

**Spotify link import**

![Spotify link importer](IMG/ss5.png)

## Install

1. Download `eclipse.exe` or the zip from [Releases](https://github.com/Caly-sys/Eclipse/releases).
2. Put it in any folder and run it. There is no installer.

The binary isn't code-signed, so Windows SmartScreen may warn you on first launch. Choose **More info**, then **Run anyway**.

<details>
<summary>SHA-256 checksums for v1.2.6</summary>

| File | SHA-256 |
|---|---|
| `eclipse.exe` | `33F1A3DA522BC529917FB0D22A846A1D1F21FF5D1CE97C2EAC5877D1618F5DB3` |
| `eclipse-v1.2.6-windows-x64.zip` | `D3AA9578E2462957EE742DFAE624BE48D00385989CD53583CA95382B93BE2A1E` |

</details>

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
| `Esc` | Leave fullscreen |
| `Ctrl + Q` | Quit |

## Streaming and downloads

Paste a public Spotify link into the **Spotify** page and press **Import**. From there you can:

- **Play** or **Shuffle** the tracks
- **Find in my library** to use your local copies
- **Save as Playlist**
- **Download All** in your chosen format

Eclipse reads only track details from Spotify. Audio comes from YouTube: it is fetched with yt-dlp, cached (up to 500 MB) and played by Eclipse. Matches are automatic, so check that you got the version you expected.

> **About quality:** YouTube audio is lossy. Saving it as FLAC or WAV makes a larger file but doesn't restore any detail, even if the app labels it Hi-Res.

Downloads are saved to the `Downloads` folder inside your Windows `Music` folder.

### YouTube API key (optional)

Imported Spotify tracks can be played and downloaded without a key. Searching YouTube Music and choosing alternative matches require a [YouTube Data API v3 key](https://developers.google.com/youtube/v3/getting-started). Add it in **Settings > Streaming** and click **Save**. It is stored in Windows Credential Manager. Google applies a daily quota to API use.

## Known issues

- The equalizer, exclusive mode, buffer size and Smart LUFS measurement are not functional yet.
- **Scan on startup**, **Ignore short clips**, the Lyrics settings, **Compact sidebar**, **Show spectrum** and **Experimental streaming** currently have no effect.
- Repeat One advances to the next track when gapless playback is on (the default).
- `.opus` and `.wv` files appear in the library but can't be played. This includes Opus downloads.
- Removing a track that is in the queue can leave the queue out of order.
- New files aren't added automatically. Run a scan.
- Downloads don't follow the music folders you choose. If `C:\music\Muse` exists, they go to its `Downloads` folder.
- Spotify imports are limited to the first 100 tracks of a playlist.

## Your data

| Location | Contents |
|---|---|
| `%APPDATA%\Eclipse\settings.json` | Settings and saved queue state |
| `%APPDATA%\Eclipse\library.db` | Tracks, playlists and play history |
| `%APPDATA%\Eclipse\lyrics_cache\` | Downloaded lyrics |
| `%APPDATA%\Eclipse\art_cache\` | Cover art |
| `%APPDATA%\Eclipse\stream_cache\` | Streamed audio |
| `%TEMP%\eclipse_art_cache\` | Temporary cover art |

To reset the app, close it and delete `%APPDATA%\Eclipse`. This removes your playlists and history. Your YouTube API key is stored separately; use **Clear** in **Settings > Streaming** to remove it.

> **Note:** when a track has no genre, Eclipse looks one up and **writes it into the audio file**.

### Network use

Eclipse has no telemetry. It connects to these services for the features shown:

| Service | Used for |
|---|---|
| LRCLIB | Lyrics, when none are found locally |
| iTunes Search and Deezer | Missing genres and cover art |
| Spotify | Imported link details and cover art |
| YouTube and Google APIs | Search, matching, streaming and downloads |

## Build from source

You need Windows, Git, [Rust](https://rustup.rs) 1.88 or newer (`x86_64-pc-windows-msvc`) and the Visual Studio C++ Build Tools with the Windows SDK.

```powershell
git clone https://github.com/Caly-sys/Eclipse.git
cd Eclipse
cargo build --release
.\target\release\eclipse.exe
```

> [!WARNING]
> Some tests use your real `%APPDATA%\Eclipse` folder: they write to the library and clear the stream cache. Back it up before running `cargo test`.

## Project layout

```text
src/
├── main.rs      Entry point and window setup
├── config.rs    Settings
├── audio/       Playback engine, queue, decoder, visualizer
├── library/     SQLite database, scanner, folder watcher, metadata lookup
├── lyrics/      LRC parser and LRCLIB client
├── streams/     Spotify import, YouTube matching, downloads
└── ui/          egui views, themes, mini-player, tray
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
