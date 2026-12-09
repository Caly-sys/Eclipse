## Eclipse v1.4.0

### Explore
- **Zero-login streaming hub**: Browse Deezer charts, genres, new releases and curated playlists, or search tracks, albums and artists. No account is needed. Album, artist and playlist pages have Play All, Shuffle, Save as Playlist and Download.
- **Import URL**: Spotify link import moved into Explore as its own tab.
- **Editorial layout**: Featured banner, frameless cover shelf, and a balanced two-column split for tracks, playlists, releases, genres and artists.

### Streaming engine
- **Match cache**: Track-to-audio matches are stored in SQLite, so replays start instantly and dead sources re-match on their own.
- **Lazy matching with next-track pre-match**: Audio is resolved only when you press play, and the next track is matched quietly in the background.
- **Precision matcher**: Ranks candidates by duration and channel, and penalizes live, cover, nightcore, slowed, sped-up and remix uploads unless the source title has them.

### Removed
- **YouTube Music page and API key settings**: Streaming and downloads still work through yt-dlp.
