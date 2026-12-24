pub mod controller;
pub mod credentials;
pub mod deezer;
pub mod downloader;
pub mod matcher;
pub mod playback;
pub mod provider;
pub mod spotify;
pub mod spotify_public;
pub mod version;
pub mod youtube;

pub use controller::{
    StreamAction, StreamCommand, StreamController, StreamEvent,
};
pub use credentials::{
    CredentialStore, SERVICE_SPOTIFY, SERVICE_YOUTUBE, USER_ACCESS_TOKEN, USER_API_KEY,
    USER_CLIENT_ID, USER_REFRESH_TOKEN,
};
pub use deezer::{
    merge_dedup_albums, merge_dedup_artist_tracks, merge_dedup_tracks,
    parse_artist_all_tracks_page_json, ArtistAlbumsPage, ArtistTopPage, ChartBundle,
    DeezerAlbumDetail, DeezerAlbumSummary, DeezerArtistDetail, DeezerArtistSummary, DeezerClient,
    DeezerError, DeezerPlaylist, DeezerPlaylistDetail, DeezerSearchBundle, GenreItem,
    ARTIST_ALBUMS_LIMIT, ARTIST_TOP_LIMIT,
};
pub use downloader::{
    cache_stream_track, get_stream_cache_dir, index_downloaded_track, job_matches_stream_track,
    lookup_track_download_state, normalize_match_title, partition_batch_download_tracks,
    probe_track_audio_specs, resolve_ffmpeg_location, resolve_tool, silent_command,
    BatchDownloadPartition, DownloadJob, DownloadManager,
    DownloadStatus, IndexedLocalTrack, LibraryDownloadIndex, StreamTrackStatus,
};
pub use matcher::*;
pub use playback::*;
pub use provider::{
    DownloadFormat, PlaybackSource, StreamPlaybackState, StreamPlaylist, StreamProvider,
    StreamSourceKind, StreamTrack,
};
pub use spotify::SpotifyProvider;
pub use spotify_public::*;
pub use youtube::YouTubeProvider;
