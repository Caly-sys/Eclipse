## Eclipse v1.5.3

Streaming & Downloads quality-of-life release adding LRCLIB lyrics fallback/picker, studio-version stream matching, optional `yt-dlp` cookies support, download queue pacing, and Explore hover/click stability fixes.

### What's New
- **LRCLIB Search Fallback & Manual Lyrics Picker**: Falls back to ranked LRCLIB search candidates when exact lookups miss, with a manual candidate picker in the lyrics panel.
- **Studio-Version Scoring & Manual Version Switcher**: Scores YouTube audio matches to prefer official studio versions over live/remix uploads and lets you switch versions manually.
- **Optional `cookies.txt` Setting**: Configure an optional `cookies.txt` file under **Settings -> Streaming -> Downloads** (with `Active` / `Missing` / `Not set` indicator, Browse, Clear, and detected-file shortcut) for YouTube bot-check mitigation.

### Fixes
- **Explore Download Button & Cursor Flicker**: Fixed `egui` hover oscillation in Explore track lists and imported tables so hovering the Download / `+` buttons no longer flickers the cursor or swallows clicks, removed the oversized full-row hover tooltip obscuring the next track, and kept the Hero Banner paused while hovering its buttons.
- **Downloads Pacing, Bot Checks & Error Cards**: Enforced sequential downloads with an interruptible 1.75s pause and `--sleep-requests 1`, added actionable YouTube bot-check detection that pauses remaining **Retry Failed** items, hardened M4A extraction arguments, and fixed duplicate hover tooltips on failed download cards so hovering/clicking delivers the full untruncated error line.
