pub mod about;
pub mod albums;
pub mod artists;
pub mod folders;
pub mod fullscreen;
pub mod genres;
pub mod home;
pub mod now_playing;
pub mod playlists;
pub mod plugins;
pub mod settings;
pub mod songs;
pub mod streams;

pub use about::render_about;
pub use albums::{render_albums, AlbumsViewState};
pub use artists::{render_artists, ArtistsViewState};
pub use folders::{render_folders, FoldersViewState};
pub use fullscreen::render_cinematic_fullscreen;
pub use genres::{render_genres, GenresViewState};
pub use home::{render_home, render_home_with_ascii};
pub use now_playing::{
    render_now_playing, render_now_playing_with_ascii, render_now_playing_with_plugins,
};
pub use playlists::{render_playlist_detail, render_playlists, PlaylistsViewState};
pub use plugins::render_plugins_tab;
pub use settings::render_settings;
pub use songs::{render_songs, render_songs_view, render_track_table, SongsViewState};
pub use streams::{render_spotify_view, StreamsViewState};
