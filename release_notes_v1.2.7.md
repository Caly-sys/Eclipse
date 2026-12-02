## Eclipse v1.2.7 — Small Fixes and Bugs

### Recently Added
- Home "Recently Added" and the Recently Added page now use one shared query, so both show the same newest tracks in the same order.
- The `ADDED` column shows real relative times (`today`, `yesterday`, `N d`, `N w`, `N mo`, `N y`) instead of placeholder text.
- Downloads from the built-in Spotify/YouTube downloader get `added = now` and appear at the top right away, with no manual scan or restart. Rescans keep each track's original added time.

### Playback, streaming and queue
- Repeat One no longer skips to the next track when gapless is on.
- Crossfade now triggers at the natural end of a track.
- Pause, volume and mute work for streamed tracks.
- Stale stream results are discarded, and auto-skip stops after 3 consecutive stream failures.
- Removing a track from the queue now keeps the queue order consistent.

### Library, downloads and settings
- New and changed files are picked up automatically, and **Scan on startup** runs an incremental scan.
- **Ignore short clips**, the Lyrics settings, **Compact sidebar**, **Show spectrum** and **Experimental streaming** now take effect.
- Hidden the settings that were not functional yet: Equalizer, Exclusive mode, Buffer and Smart LUFS.
- Downloads go to your configured music folder as M4A or MP3. No more fake Hi-Res or FLAC labels, and failed indexing is reported as a failure.
- Cancelling a download and retrying it immediately now works.

### Safety and polish
- Fixed a crash when truncating playlist names with Japanese text or emoji.
- Settings are saved atomically, and a corrupt settings file is backed up instead of being lost.
- The YouTube API key is sent in a header instead of the URL.
- Writing genres into audio file tags is now opt-in (**Settings > Library**).
- The Streaming settings tab no longer reads the disk and database every frame.
- Tests no longer touch your real app data, and a Windows CI workflow was added.

---
**Binary verification:**
- `SHA256(eclipse.exe) = 297F681AF8F80A2EA87EE22F5E30412943F8E4C20988B1455D259D4D7DA91CF2`
- `SHA256(eclipse-v1.2.7-windows-x64.zip) = C4DA0CD7DCC22FDABFF93C77F79E07018FF0E6A6D1B803F8D9A1FE132BB1B1B5`
