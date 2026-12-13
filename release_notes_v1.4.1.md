## Eclipse v1.4.1

### Search & Discovery
- **Titlebar Search Popover**: Focusing the top search bar now opens a floating dropdown with persisted Recent Searches, instant local track/album/artist/playlist hits, debounced online Deezer results, and quick `+` queue actions.
- **Artist Discography & Paging**: Removed the 25-track cap on Explore Artist pages (`limit=50` + `Load more tracks`) and added a paginated **Albums** tab sorted newest-first with release year/type subtitles and `< Back` return navigation.

### Downloads & Library Sync
- **Saved Track Detection**: Stream tracklists now highlight tracks already in your library (`SAVED` badge), update batch buttons to `Download Missing (M)` / `All Saved`, block accidental duplicate active downloads, and keep explicit `Re-download` in the context menu.
- **Persistent Download Queue**: Active queued/interrupted downloads and recent history persist in SQLite and resume automatically on relaunch.

### Fixes
- Fixed UI-thread freezes during batch downloads using non-blocking snapshots and debounced library scans, and updated download badges to match dark theme tokens.
- Fixed right-aligned track durations clipping past the viewport edge on Explore and Artist rows.
