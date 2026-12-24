use crate::config::app_data_dir;
use crate::library::model::{Playlist, Track};
use rusqlite::{params, Connection, Result};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn now_unix_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

const TRACK_SELECT_COLS: &str = "id, path, COALESCE(title,''), COALESCE(artist,''), COALESCE(albumartist,''),
    COALESCE(album,''), COALESCE(genre,''), COALESCE(year,0), COALESCE(track,0),
    COALESCE(duration,0.0), COALESCE(bitrate,0), COALESCE(samplerate,0),
    COALESCE(channels,2), COALESCE(codec,''), COALESCE(filesize,0),
    COALESCE(play_count,0), COALESCE(favorite,0), COALESCE(has_art,0), COALESCE(folder,''), COALESCE(added,0.0),
    trim_start_ms, trim_end_ms";

const TRACK_SELECT_COLS_T: &str = "t.id, t.path, COALESCE(t.title,''), COALESCE(t.artist,''), COALESCE(t.albumartist,''),
    COALESCE(t.album,''), COALESCE(t.genre,''), COALESCE(t.year,0), COALESCE(t.track,0),
    COALESCE(t.duration,0.0), COALESCE(t.bitrate,0), COALESCE(t.samplerate,0),
    COALESCE(t.channels,2), COALESCE(t.codec,''), COALESCE(t.filesize,0),
    COALESCE(t.play_count,0), COALESCE(t.favorite,0), COALESCE(t.has_art,0), COALESCE(t.folder,''), COALESCE(t.added,0.0),
    t.trim_start_ms, t.trim_end_ms";

pub const MIN_TRIM_SPAN_MS: u64 = 1_000;
pub const DEFAULT_STREAM_MATCH_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// Normalizes and validates non-destructive intro/outro trim bounds against track duration.
pub fn validate_trim_bounds(
    trim_start_ms: Option<u64>,
    trim_end_ms: Option<u64>,
    duration_ms: u64,
) -> std::result::Result<(Option<u64>, Option<u64>), String> {
    let mut start = trim_start_ms.map(|s| if duration_ms > 0 { s.min(duration_ms) } else { s });
    let mut end = trim_end_ms.map(|e| if duration_ms > 0 { e.min(duration_ms) } else { e });

    if start == Some(0) {
        start = None;
    }
    if duration_ms > 0 && end.is_some_and(|e| e >= duration_ms) {
        end = None;
    }

    let eff_start = start.unwrap_or(0);
    if duration_ms > 0 {
        let eff_end = end.unwrap_or(duration_ms);
        if eff_start >= eff_end {
            return Err("Start trim must be earlier than end trim.".to_string());
        }
        if eff_end.saturating_sub(eff_start) < MIN_TRIM_SPAN_MS {
            return Err("Remaining playable region must be at least 1.0 second.".to_string());
        }
    } else if let Some(e) = end {
        if eff_start >= e {
            return Err("Start trim must be earlier than end trim.".to_string());
        }
        if e.saturating_sub(eff_start) < MIN_TRIM_SPAN_MS {
            return Err("Remaining playable region must be at least 1.0 second.".to_string());
        }
    }

    Ok((start, end))
}

fn map_track_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    let trim_start_ms = row
        .get::<_, Option<i64>>(20)
        .ok()
        .flatten()
        .and_then(|v| u64::try_from(v).ok());
    let trim_end_ms = row
        .get::<_, Option<i64>>(21)
        .ok()
        .flatten()
        .and_then(|v| u64::try_from(v).ok());
    Ok(Track {
        id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        album_artist: row.get(4)?,
        album: row.get(5)?,
        genre: row.get(6)?,
        year: row.get(7)?,
        track_number: row.get(8)?,
        duration_secs: row.get(9)?,
        bitrate_kbps: row.get(10)?,
        sample_rate: row.get(11)?,
        channels: row.get(12)?,
        format: row.get(13)?,
        file_size: row.get(14)?,
        play_count: row.get(15)?,
        favorite: row.get::<_, i32>(16)? != 0,
        has_art: row.get::<_, i32>(17)? != 0,
        folder: row.get(18)?,
        added_at: row.get(19)?,
        trim_start_ms,
        trim_end_ms,
    })
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

pub type LibraryDatabase = Database;

impl Database {
    fn init_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT UNIQUE NOT NULL,
                source TEXT DEFAULT 'local',
                url TEXT,
                thumb TEXT,
                title TEXT DEFAULT '',
                artist TEXT DEFAULT '',
                albumartist TEXT DEFAULT '',
                album TEXT DEFAULT '',
                genre TEXT DEFAULT '',
                year INTEGER DEFAULT 0,
                track INTEGER DEFAULT 0,
                tracktotal INTEGER DEFAULT 0,
                disc INTEGER DEFAULT 0,
                disctotal INTEGER DEFAULT 0,
                composer TEXT,
                comment TEXT,
                duration REAL DEFAULT 0.0,
                bitrate INTEGER DEFAULT 0,
                samplerate INTEGER DEFAULT 0,
                bitdepth INTEGER DEFAULT 0,
                channels INTEGER DEFAULT 2,
                codec TEXT DEFAULT '',
                lossless INTEGER DEFAULT 0,
                filesize INTEGER DEFAULT 0,
                mtime REAL DEFAULT 0,
                added REAL DEFAULT 0,
                play_count INTEGER DEFAULT 0,
                skip_count INTEGER DEFAULT 0,
                last_played REAL,
                favorite INTEGER DEFAULT 0,
                rating INTEGER DEFAULT 0,
                has_art INTEGER DEFAULT 0,
                rg_track REAL,
                rg_album REAL,
                lufs REAL,
                peak REAL,
                dr REAL,
                folder TEXT DEFAULT '',
                trim_start_ms INTEGER DEFAULT NULL,
                trim_end_ms INTEGER DEFAULT NULL
            );
            CREATE INDEX IF NOT EXISTS ix_artist ON tracks(artist);
            CREATE INDEX IF NOT EXISTS ix_album ON tracks(album);

            CREATE TABLE IF NOT EXISTS playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                created REAL DEFAULT 0.0,
                description TEXT DEFAULT '',
                smart TEXT DEFAULT '',
                origin TEXT DEFAULT '',
                link TEXT DEFAULT '',
                thumb TEXT DEFAULT '',
                synced REAL DEFAULT 0.0,
                cover_path TEXT DEFAULT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_items (
                playlist_id INTEGER NOT NULL,
                track_id INTEGER NOT NULL,
                pos INTEGER DEFAULT 0,
                PRIMARY KEY (playlist_id, track_id)
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track_id INTEGER NOT NULL,
                timestamp REAL NOT NULL
            );

            CREATE TABLE IF NOT EXISTS stream_cache (
                key TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                data TEXT NOT NULL,
                updated_at REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ix_stream_cache_key ON stream_cache(key);

            CREATE TABLE IF NOT EXISTS stream_match_cache (
                provider_key TEXT PRIMARY KEY,
                youtube_video_id TEXT NOT NULL,
                title TEXT NOT NULL,
                channel TEXT NOT NULL,
                duration_secs REAL NOT NULL,
                updated_at REAL NOT NULL
            );

            CREATE TABLE IF NOT EXISTS stream_version_overrides (
                track_key TEXT PRIMARY KEY,
                source_id TEXT NOT NULL,
                title TEXT NOT NULL,
                channel TEXT NOT NULL,
                duration_sec INTEGER,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lyrics_cache (
                track_key TEXT PRIMARY KEY,
                raw_lyrics TEXT NOT NULL,
                source TEXT NOT NULL,
                updated_at REAL NOT NULL
            );

            CREATE TABLE IF NOT EXISTS track_lyrics_offsets (
                track_key TEXT PRIMARY KEY,
                offset_ms INTEGER NOT NULL DEFAULT 0,
                updated_at REAL NOT NULL
            );

            CREATE TABLE IF NOT EXISTS download_jobs (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT,
                duration_secs INTEGER,
                source_url TEXT,
                provider_key TEXT,
                cover_url TEXT,
                format TEXT NOT NULL,
                status TEXT NOT NULL,
                output_path TEXT,
                error_msg TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ix_download_jobs_status_updated
                ON download_jobs(status, updated_at DESC);

            CREATE TABLE IF NOT EXISTS recent_searches (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                item_key TEXT NOT NULL,
                title TEXT NOT NULL,
                subtitle TEXT NOT NULL,
                cover_ref TEXT,
                source TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(kind, item_key)
            );
            CREATE INDEX IF NOT EXISTS ix_recent_searches_updated
                ON recent_searches(updated_at DESC);

            CREATE TABLE IF NOT EXISTS plugin_settings (
                plugin_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY(plugin_id, key)
            );",
        )?;

        // Migrate legacy `history(track_id, ts)` databases so history reads/writes do not fail.
        let mut stmt = conn.prepare("PRAGMA table_info(history)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if cols.iter().any(|c| c == "ts") && !cols.iter().any(|c| c == "timestamp") {
            conn.execute_batch("ALTER TABLE history RENAME COLUMN ts TO timestamp;")?;
        }

        // Safely add `cover_path` column to legacy `playlists` tables if missing.
        let mut pl_stmt = conn.prepare("PRAGMA table_info(playlists)")?;
        let pl_cols: Vec<String> = pl_stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if !pl_cols.is_empty() && !pl_cols.iter().any(|c| c == "cover_path") {
            conn.execute_batch("ALTER TABLE playlists ADD COLUMN cover_path TEXT DEFAULT NULL;")?;
        }

        // Safely add non-destructive trim columns to legacy `tracks` tables if missing.
        let mut tr_stmt = conn.prepare("PRAGMA table_info(tracks)")?;
        let tr_cols: Vec<String> = tr_stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if !tr_cols.is_empty() {
            if !tr_cols.iter().any(|c| c == "trim_start_ms") {
                conn.execute_batch("ALTER TABLE tracks ADD COLUMN trim_start_ms INTEGER DEFAULT NULL;")?;
            }
            if !tr_cols.iter().any(|c| c == "trim_end_ms") {
                conn.execute_batch("ALTER TABLE tracks ADD COLUMN trim_end_ms INTEGER DEFAULT NULL;")?;
            }
        }

        // Migrate legacy `stream_match_cache(spotify_id, ...)` to `provider_key` before indexing.
        let mut sm_stmt = conn.prepare("PRAGMA table_info(stream_match_cache)")?;
        let sm_cols: Vec<String> = sm_stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if sm_cols.iter().any(|c| c == "spotify_id") && !sm_cols.iter().any(|c| c == "provider_key")
        {
            conn.execute_batch(
                "ALTER TABLE stream_match_cache RENAME COLUMN spotify_id TO provider_key;",
            )?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS ix_stream_match_cache_provider ON stream_match_cache(provider_key);",
        )?;

        Ok(())
    }

    pub fn open() -> Result<Self> {
        let db_path = app_data_dir().join("library.db");
        Self::open_at(&db_path)
    }

    pub fn open_at(db_path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;");
        Self::init_schema(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    #[inline]
    pub fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn checkpoint(&self) {
        if let Ok(conn) = self.conn.try_lock() {
            let _ = conn.execute_batch("PRAGMA busy_timeout = 250;");
            if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
                eprintln!("[WARN] SQLite WAL checkpoint failed: {err}");
            }
            let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
        } else {
            eprintln!("[WARN] Skipped SQLite WAL checkpoint on exit: database lock busy");
        }
    }

    pub fn upsert_tracks_batch(&self, tracks: &[Track]) -> Result<usize> {
        if tracks.is_empty() {
            return Ok(0);
        }
        let now = now_unix_secs();
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        {
            // Keep `added` out of ON CONFLICT DO UPDATE so routine rescans preserve first-seen timestamp.
            let mut stmt = tx.prepare_cached(
                "INSERT INTO tracks (
                    path, title, artist, albumartist, album, genre, year, track,
                    duration, bitrate, samplerate, channels, codec, filesize,
                    has_art, folder, added
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                ON CONFLICT(path) DO UPDATE SET
                    title = excluded.title,
                    artist = excluded.artist,
                    albumartist = excluded.albumartist,
                    album = excluded.album,
                    genre = excluded.genre,
                    year = excluded.year,
                    track = excluded.track,
                    duration = excluded.duration,
                    bitrate = excluded.bitrate,
                    samplerate = excluded.samplerate,
                    channels = excluded.channels,
                    codec = excluded.codec,
                    filesize = excluded.filesize,
                    has_art = excluded.has_art,
                    folder = excluded.folder;",
            )?;

            for t in tracks {
                let added = if t.added_at > 0.0 { t.added_at } else { now };
                stmt.execute(params![
                    t.path,
                    t.title,
                    t.artist,
                    t.album_artist,
                    t.album,
                    t.genre,
                    t.year,
                    t.track_number,
                    t.duration_secs,
                    t.bitrate_kbps,
                    t.sample_rate,
                    t.channels,
                    t.format,
                    t.file_size,
                    t.has_art as i32,
                    t.folder,
                    added,
                ])?;
            }
        }
        tx.commit()?;
        Ok(tracks.len())
    }

    pub fn insert_track(&self, t: &Track) -> Result<i64> {
        self.upsert_track(t)
    }

    pub fn upsert_track(&self, t: &Track) -> Result<i64> {
        let added = if t.added_at > 0.0 {
            t.added_at
        } else {
            now_unix_secs()
        };
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO tracks (
                path, title, artist, albumartist, album, genre, year, track,
                duration, bitrate, samplerate, channels, codec, filesize,
                has_art, folder, added
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            ON CONFLICT(path) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                albumartist = excluded.albumartist,
                album = excluded.album,
                genre = excluded.genre,
                year = excluded.year,
                track = excluded.track,
                duration = excluded.duration,
                bitrate = excluded.bitrate,
                samplerate = excluded.samplerate,
                channels = excluded.channels,
                codec = excluded.codec,
                filesize = excluded.filesize,
                has_art = excluded.has_art,
                folder = excluded.folder;",
            params![
                t.path,
                t.title,
                t.artist,
                t.album_artist,
                t.album,
                t.genre,
                t.year,
                t.track_number,
                t.duration_secs,
                t.bitrate_kbps,
                t.sample_rate,
                t.channels,
                t.format,
                t.file_size,
                t.has_art as i32,
                t.folder,
                added,
            ],
        )?;

        let mut stmt = conn.prepare("SELECT id FROM tracks WHERE path = ?1")?;
        let id: i64 = stmt.query_row(params![t.path], |row| row.get(0))?;
        Ok(id)
    }

    pub fn set_track_added_at(&self, track_id: i64, added_at: f64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET added = ?1 WHERE id = ?2",
            params![added_at, track_id],
        )?;
        Ok(())
    }

    pub fn get_all_tracks(&self) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track ASC"
        );
        let mut stmt = conn.prepare(&sql)?;

        let rows = stmt.query_map([], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_track_by_id(&self, id: i64) -> Result<Option<Track>> {
        let conn = self.lock_conn();
        let sql = format!("SELECT {TRACK_SELECT_COLS} FROM tracks WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;

        let mut rows = stmt.query_map(params![id], map_track_row)?;
        if let Some(track) = rows.next() {
            Ok(Some(track?))
        } else {
            Ok(None)
        }
    }

    pub fn toggle_favorite(&self, id: i64) -> Result<bool> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET favorite = CASE WHEN favorite = 1 THEN 0 ELSE 1 END WHERE id = ?1",
            params![id],
        )?;
        let mut stmt = conn.prepare("SELECT favorite FROM tracks WHERE id = ?1")?;
        let fav: i32 = stmt.query_row(params![id], |r| r.get(0))?;
        Ok(fav != 0)
    }

    pub fn increment_play_count(&self, id: i64) -> Result<()> {
        let now = now_unix_secs();
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET play_count = play_count + 1, last_played = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        conn.execute(
            "INSERT INTO history (track_id, timestamp) VALUES (?1, ?2)",
            params![id, now],
        )?;
        Ok(())
    }

    pub fn update_track_has_art(&self, path: &str, has_art: bool) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET has_art = ?1 WHERE path = ?2",
            params![has_art as i32, path],
        )?;
        Ok(())
    }

    pub fn get_track_by_path(&self, path: &str) -> Result<Option<Track>> {
        let conn = self.lock_conn();
        let sql = format!("SELECT {TRACK_SELECT_COLS} FROM tracks WHERE path = ?1");
        let mut stmt = conn.prepare(&sql)?;

        let mut rows = stmt.query_map(params![path], map_track_row)?;
        if let Some(track) = rows.next() {
            Ok(Some(track?))
        } else {
            Ok(None)
        }
    }

    pub fn update_track_genre(&self, track_id: i64, genre: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET genre = ?1 WHERE id = ?2",
            params![genre, track_id],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_track_metadata(
        &self,
        track_id: i64,
        title: &str,
        artist: &str,
        album: &str,
        has_art: bool,
        file_size: u64,
        mtime: f64,
    ) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET title = ?1, artist = ?2, album = ?3, has_art = ?4, filesize = ?5, mtime = ?6 WHERE id = ?7",
            params![title, artist, album, has_art as i32, file_size, mtime, track_id],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_track_plugin_metadata(
        &self,
        track_id: i64,
        title: &str,
        artist: &str,
        album: &str,
        year: Option<u32>,
        track_number: Option<u32>,
        has_art: bool,
        file_size: u64,
        mtime: f64,
    ) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks
             SET title = ?1,
                 artist = ?2,
                 album = ?3,
                 year = COALESCE(?4, year),
                 track = COALESCE(?5, track),
                 has_art = ?6,
                 filesize = ?7,
                 mtime = ?8
             WHERE id = ?9",
            params![
                title,
                artist,
                album,
                year.map(|y| y as i32),
                track_number.map(|n| n as i32),
                has_art as i32,
                file_size,
                mtime,
                track_id
            ],
        )?;
        Ok(())
    }

    pub fn get_plugin_settings(
        &self,
        plugin_id: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        let conn = self.lock_conn();
        let mut stmt =
            conn.prepare("SELECT key, value FROM plugin_settings WHERE plugin_id = ?1")?;
        let rows = stmt.query_map(params![plugin_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map = std::collections::HashMap::new();
        for (k, v) in rows.flatten() {
            map.insert(k, v);
        }
        Ok(map)
    }

    pub fn get_plugin_setting(&self, plugin_id: &str, key: &str) -> Result<Option<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn
            .prepare("SELECT value FROM plugin_settings WHERE plugin_id = ?1 AND key = ?2")?;
        let mut rows = stmt.query(params![plugin_id, key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn set_plugin_settings(&self, plugin_id: &str, entries: &[(String, String)]) -> Result<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO plugin_settings (plugin_id, key, value)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(plugin_id, key) DO UPDATE SET value = excluded.value",
            )?;
            for (k, v) in entries {
                stmt.execute(params![plugin_id, k, v])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_track_trim(
        &self,
        track_id: i64,
        trim_start_ms: Option<u64>,
        trim_end_ms: Option<u64>,
    ) -> Result<()> {
        let s: Option<i64> = trim_start_ms.and_then(|v| i64::try_from(v).ok());
        let e: Option<i64> = trim_end_ms.and_then(|v| i64::try_from(v).ok());
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET trim_start_ms = ?1, trim_end_ms = ?2 WHERE id = ?3",
            params![s, e, track_id],
        )?;
        Ok(())
    }

    pub fn get_tracks_with_missing_genre(&self) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks
             WHERE genre IS NULL 
                OR TRIM(genre) = '' 
                OR LOWER(TRIM(genre)) = 'unknown' 
                OR LOWER(TRIM(genre)) = 'unknown genre'
             ORDER BY id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;

        let rows = stmt.query_map([], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_all_genres_with_counts(&self) -> Result<Vec<(String, usize)>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT TRIM(genre) AS g, COUNT(*) AS cnt
             FROM tracks
             WHERE genre IS NOT NULL 
               AND TRIM(genre) != '' 
               AND LOWER(TRIM(genre)) != 'unknown' 
               AND LOWER(TRIM(genre)) != 'unknown genre'
             GROUP BY LOWER(TRIM(genre))
             ORDER BY cnt DESC, g COLLATE NOCASE ASC",
        )?;

        let rows = stmt.query_map([], |row| {
            let genre: String = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok((genre, count as usize))
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_tracks_by_genre(&self, genre: &str) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks
             WHERE LOWER(TRIM(genre)) = LOWER(TRIM(?1))
             ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track ASC"
        );
        let mut stmt = conn.prepare(&sql)?;

        let rows = stmt.query_map(params![genre], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_playlists(&self) -> Result<Vec<Playlist>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, COALESCE(p.created, 0.0), COALESCE(p.description, ''),
                    COUNT(pi.track_id) as track_count,
                    p.cover_path
             FROM playlists p
             LEFT JOIN playlist_items pi ON p.id = pi.playlist_id
             GROUP BY p.id
             ORDER BY p.name COLLATE NOCASE",
        )?;

        let rows = stmt.query_map([], |row| {
            let cover_raw: Option<String> = row.get(5)?;
            let cover_path = cover_raw.filter(|s| !s.trim().is_empty());
            Ok(Playlist {
                id: row.get(0)?,
                name: row.get(1)?,
                created: row.get(2)?,
                description: row.get(3)?,
                track_count: row.get::<_, i64>(4)? as usize,
                cover_path,
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn create_playlist(&self, name: &str) -> Result<i64> {
        let conn = self.lock_conn();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        conn.execute(
            "INSERT INTO playlists (name, created, description) VALUES (?1, ?2, '')",
            params![name, now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", params![id])?;
        conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn update_playlist(&self, id: i64, name: &str, cover_path: Option<&str>) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE playlists SET name = ?1, cover_path = ?2 WHERE id = ?3",
            params![name, cover_path, id],
        )?;
        Ok(())
    }

    pub fn get_playlist_cover_path(&self, id: i64) -> Result<Option<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT cover_path FROM playlists WHERE id = ?1")?;
        let cover: Option<String> = stmt
            .query_row(params![id], |row| row.get(0))
            .ok()
            .flatten();
        Ok(cover.filter(|s| !s.trim().is_empty()))
    }

    pub fn add_to_playlist(&self, playlist_id: i64, track_id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT OR IGNORE INTO playlist_items (playlist_id, track_id, pos)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(pos), 0) + 1 FROM playlist_items WHERE playlist_id = ?1))",
            params![playlist_id, track_id],
        )?;
        Ok(())
    }

    #[inline]
    pub fn add_track_to_playlist(&self, playlist_id: i64, track_id: i64) -> Result<()> {
        self.add_to_playlist(playlist_id, track_id)
    }

    pub fn remove_from_playlist(&self, playlist_id: i64, track_id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM playlist_items WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )?;
        Ok(())
    }

    pub fn get_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS_T} FROM tracks t
             INNER JOIN playlist_items pi ON t.id = pi.track_id
             WHERE pi.playlist_id = ?1
             ORDER BY pi.pos ASC"
        );
        let mut stmt = conn.prepare(&sql)?;

        let rows = stmt.query_map(params![playlist_id], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_recent_history(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS_T} FROM tracks t
             INNER JOIN (
                 SELECT track_id, MAX(timestamp) as ts FROM history GROUP BY track_id ORDER BY ts DESC LIMIT ?1
             ) h ON t.id = h.track_id
             ORDER BY h.ts DESC"
        );
        let mut stmt = conn.prepare(&sql)?;

        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_smart_recently_played(&self, limit: usize) -> Result<Vec<Track>> {
        let history = self.get_recent_history(limit).unwrap_or_default();
        if !history.is_empty() {
            return Ok(history);
        }
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks WHERE play_count > 0 ORDER BY COALESCE(last_played, 0) DESC, play_count DESC, id DESC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_smart_most_played(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY play_count DESC, title COLLATE NOCASE ASC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_smart_recently_added(&self, limit: usize) -> Result<Vec<Track>> {
        self.get_recently_added(limit)
    }

    pub fn get_smart_favorites(&self) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks WHERE favorite != 0 ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_smart_never_played(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks WHERE play_count = 0 ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track ASC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_smart_random_discovery(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY RANDOM() LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_top_played_tracks(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY play_count DESC, id ASC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_top_played(&self, limit: usize) -> Result<Vec<Track>> {
        self.get_top_played_tracks(limit)
    }

    pub fn get_recently_added_tracks(&self, limit: usize) -> Result<Vec<Track>> {
        self.get_recently_added(limit)
    }

    pub fn get_recently_added(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.lock_conn();
        let sql = format!(
            "SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY COALESCE(added, 0.0) DESC, id DESC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_track_row)?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_most_recent_or_first_track(&self) -> Option<Track> {
        if let Ok(history) = self.get_recent_history(1) {
            if let Some(track) = history.into_iter().next() {
                return Some(track);
            }
        }
        let conn = self.conn.lock().ok()?;
        let sql = format!("SELECT {TRACK_SELECT_COLS} FROM tracks ORDER BY id ASC LIMIT 1");
        let mut stmt = conn.prepare(&sql).ok()?;
        let mut rows = stmt.query_map([], map_track_row).ok()?;
        rows.next()?.ok()
    }

    pub fn get_total_listening_hours(&self) -> f64 {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return 0.0,
        };

        let track_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap_or(0);

        if track_count == 0 {
            return 0.0;
        }

        let total_secs: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(duration * play_count), 0.0) FROM tracks",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0.0);

        let hours = total_secs / 3600.0;
        hours.max(0.1)
    }

    pub fn total_listening_time_hours(&self) -> f64 {
        self.get_total_listening_hours()
    }

    pub fn set_track_play_count(&self, id: i64, count: u32) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE tracks SET play_count = ?1 WHERE id = ?2",
            params![count, id],
        )?;
        Ok(())
    }

    /// Retrieve cached streaming metadata JSON by unique key.
    pub fn get_stream_cache(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT data FROM stream_cache WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        if let Some(row) = rows.next()? {
            let data: String = row.get(0)?;
            Ok(Some(data))
        } else {
            Ok(None)
        }
    }

    /// Insert or update streaming metadata JSON in the cache table.
    pub fn set_stream_cache(
        &self,
        key: &str,
        provider: &str,
        resource_type: &str,
        data: &str,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        conn.execute(
            "INSERT INTO stream_cache (key, provider, resource_type, data, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key) DO UPDATE SET
                 provider = excluded.provider,
                 resource_type = excluded.resource_type,
                 data = excluded.data,
                 updated_at = excluded.updated_at;",
            params![key, provider, resource_type, data, now],
        )?;
        Ok(())
    }

    /// Delete a cached streaming entry by key.
    pub fn delete_stream_cache(&self, key: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM stream_cache WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Clear all cached streaming metadata entries.
    pub fn clear_stream_cache(&self) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM stream_cache", [])?;
        Ok(())
    }

    /// Retrieve a cached stream match pairing with optional TTL staleness check (in seconds).
    pub fn get_cached_stream_match(
        &self,
        provider_key: &str,
        max_age_secs: Option<i64>,
    ) -> Result<Option<StreamMatchCacheEntry>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT provider_key, youtube_video_id, title, channel, duration_secs, updated_at
             FROM stream_match_cache WHERE provider_key = ?1",
        )?;
        let mut rows = stmt.query(params![provider_key])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };

        let duration_f: f64 = row.get(4)?;
        let updated_f: f64 = row.get(5)?;
        if let Some(max_age) = max_age_secs {
            let now_secs = now_unix_secs();
            if max_age <= 0 || (now_secs - updated_f) > max_age as f64 {
                return Ok(None);
            }
        }

        Ok(Some(StreamMatchCacheEntry {
            provider_key: row.get(0)?,
            youtube_id: row.get(1)?,
            matched_title: row.get(2)?,
            channel: row.get(3)?,
            duration_secs: duration_f.round() as i64,
            updated_at: updated_f as i64,
        }))
    }

    /// Cache or update a stream match pairing keyed by provider key.
    pub fn upsert_stream_match(
        &self,
        provider_key: &str,
        youtube_id: &str,
        matched_title: &str,
        channel: &str,
        duration_secs: f64,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = now_unix_secs();
        conn.execute(
            "INSERT INTO stream_match_cache (provider_key, youtube_video_id, title, channel, duration_secs, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(provider_key) DO UPDATE SET
                 youtube_video_id = excluded.youtube_video_id,
                 title = excluded.title,
                 channel = excluded.channel,
                 duration_secs = excluded.duration_secs,
                 updated_at = excluded.updated_at;",
            params![provider_key, youtube_id, matched_title, channel, duration_secs, now],
        )?;
        Ok(())
    }

    /// Invalidate (delete) a cached stream match pairing by provider key.
    pub fn invalidate_stream_match(&self, provider_key: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM stream_match_cache WHERE provider_key = ?1",
            params![provider_key],
        )?;
        Ok(())
    }

    /// Retrieve a cached stream match pairing (e.g. provider_key -> youtube_video_id).
    pub fn get_stream_match(&self, spotify_id: &str) -> Result<Option<StreamMatchRecord>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT provider_key, youtube_video_id, title, channel, duration_secs, updated_at
             FROM stream_match_cache WHERE provider_key = ?1",
        )?;
        let mut rows = stmt.query(params![spotify_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(StreamMatchRecord {
                spotify_id: row.get(0)?,
                youtube_video_id: row.get(1)?,
                title: row.get(2)?,
                channel: row.get(3)?,
                duration_secs: row.get(4)?,
                updated_at: row.get(5)?,
            }))
        } else {
            Ok(None)
        }
    }

    /// Cache or update a stream match pairing.
    pub fn set_stream_match(
        &self,
        spotify_id: &str,
        youtube_video_id: &str,
        title: &str,
        channel: &str,
        duration_secs: f64,
    ) -> Result<()> {
        self.upsert_stream_match(spotify_id, youtube_video_id, title, channel, duration_secs)
    }

    /// Delete a cached stream match pairing.
    pub fn delete_stream_match(&self, spotify_id: &str) -> Result<()> {
        self.invalidate_stream_match(spotify_id)
    }

    /// Clear all cached stream match pairings.
    pub fn clear_stream_match_cache(&self) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM stream_match_cache", [])?;
        Ok(())
    }

    /// Retrieve a persisted manual version override for a resolved stream track.
    pub fn get_stream_version_override(
        &self,
        track_key: &str,
    ) -> Result<Option<StreamVersionOverride>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT track_key, source_id, title, channel, duration_sec, updated_at
             FROM stream_version_overrides WHERE track_key = ?1",
        )?;
        let mut rows = stmt.query(params![track_key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(StreamVersionOverride {
                track_key: row.get(0)?,
                source_id: row.get(1)?,
                title: row.get(2)?,
                channel: row.get(3)?,
                duration_sec: row.get(4)?,
                updated_at: row.get(5)?,
            }))
        } else {
            Ok(None)
        }
    }

    /// Upsert a persistent manual version override for a resolved stream track.
    pub fn upsert_stream_version_override(
        &self,
        track_key: &str,
        source_id: &str,
        title: &str,
        channel: &str,
        duration_sec: Option<i64>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = now_unix_secs() as i64;
        conn.execute(
            "INSERT INTO stream_version_overrides (track_key, source_id, title, channel, duration_sec, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(track_key) DO UPDATE SET
                 source_id = excluded.source_id,
                 title = excluded.title,
                 channel = excluded.channel,
                 duration_sec = excluded.duration_sec,
                 updated_at = excluded.updated_at;",
            params![track_key, source_id, title, channel, duration_sec, now],
        )?;
        Ok(())
    }

    /// Delete a manual version override so the track returns to automatic studio-version resolution.
    pub fn delete_stream_version_override(&self, track_key: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM stream_version_overrides WHERE track_key = ?1",
            params![track_key],
        )?;
        Ok(())
    }

    /// Look up cached raw lyrics (ELRC/LRC/plain) and source tag for `track_key`.
    pub fn get_cached_lyrics(&self, track_key: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock_conn();
        match conn.query_row(
            "SELECT raw_lyrics, source FROM lyrics_cache WHERE track_key = ?1",
            params![track_key],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ) {
            Ok(pair) => Ok(Some(pair)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Persist raw lyrics content in `library.db` so repeated loads require zero network/file parsing.
    pub fn save_cached_lyrics(&self, track_key: &str, raw_lyrics: &str, source: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        conn.execute(
            "INSERT INTO lyrics_cache (track_key, raw_lyrics, source, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(track_key) DO UPDATE SET
                 raw_lyrics = excluded.raw_lyrics,
                 source = excluded.source,
                 updated_at = excluded.updated_at;",
            params![track_key, raw_lyrics, source, now],
        )?;
        Ok(())
    }

    /// Delete cached lyrics for `track_key` (used by explicit `lyrics refetch`).
    pub fn delete_cached_lyrics(&self, track_key: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM lyrics_cache WHERE track_key = ?1",
            params![track_key],
        )?;
        Ok(())
    }

    /// Read persisted per-track lyrics sync offset in milliseconds (defaults to 0).
    pub fn get_track_lyrics_offset(&self, track_key: &str) -> Result<i64> {
        let conn = self.lock_conn();
        match conn.query_row(
            "SELECT offset_ms FROM track_lyrics_offsets WHERE track_key = ?1",
            params![track_key],
            |row| row.get::<_, i64>(0),
        ) {
            Ok(offset) => Ok(offset),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// Persist per-track lyrics sync offset in milliseconds.
    pub fn set_track_lyrics_offset(&self, track_key: &str, offset_ms: i64) -> Result<()> {
        let conn = self.lock_conn();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        conn.execute(
            "INSERT INTO track_lyrics_offsets (track_key, offset_ms, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(track_key) DO UPDATE SET
                 offset_ms = excluded.offset_ms,
                 updated_at = excluded.updated_at;",
            params![track_key, offset_ms, now],
        )?;
        Ok(())
    }

    /// Delete all stream tracks from the database so only local tracks remain.
    /// Cleans up corresponding references in `playlist_items` and `history`.
    /// Returns the number of stream tracks deleted.
    pub fn delete_all_stream_tracks(&self) -> Result<usize> {
        let conn = self.lock_conn();
        // 1. Remove references from playlist_items
        conn.execute(
            "DELETE FROM playlist_items WHERE track_id IN (
                SELECT id FROM tracks 
                WHERE source = 'stream' 
                   OR codec = 'STREAM' 
                   OR path LIKE 'stream:%' 
                   OR path LIKE 'spotify:%' 
                   OR path LIKE 'youtube:%' 
                   OR path LIKE 'http://%' 
                   OR path LIKE 'https://%'
            )",
            [],
        )?;
        // 2. Remove references from history
        conn.execute(
            "DELETE FROM history WHERE track_id IN (
                SELECT id FROM tracks 
                WHERE source = 'stream' 
                   OR codec = 'STREAM' 
                   OR path LIKE 'stream:%' 
                   OR path LIKE 'spotify:%' 
                   OR path LIKE 'youtube:%' 
                   OR path LIKE 'http://%' 
                   OR path LIKE 'https://%'
            )",
            [],
        )?;
        // 3. Delete from tracks table
        let deleted = conn.execute(
            "DELETE FROM tracks 
            WHERE source = 'stream' 
               OR codec = 'STREAM' 
               OR path LIKE 'stream:%' 
               OR path LIKE 'spotify:%' 
               OR path LIKE 'youtube:%' 
               OR path LIKE 'http://%' 
               OR path LIKE 'https://%'",
            [],
        )?;
        Ok(deleted)
    }

    /// Count all stream tracks currently stored in the database.
    pub fn get_stream_tracks_count(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM tracks 
            WHERE source = 'stream' 
               OR codec = 'STREAM' 
               OR path LIKE 'stream:%' 
               OR path LIKE 'spotify:%' 
               OR path LIKE 'youtube:%' 
               OR path LIKE 'http://%' 
               OR path LIKE 'https://%'",
            [],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    /// Transactionally delete a track from the database.
    /// Also cleanly removes referencing rows from `playlist_items`, `playlist_tracks` (if exists),
    /// and `history`.
    pub fn delete_track(&self, track_id: i64) -> Result<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;

        // Cleanly remove any referencing rows from playlist_items
        tx.execute(
            "DELETE FROM playlist_items WHERE track_id = ?1",
            params![track_id],
        )?;

        // If an optional playlist_tracks table exists in the schema, cleanly remove references from it as well
        let has_playlist_tracks: bool = match tx.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='playlist_tracks'",
            [],
            |row| row.get::<_, i64>(0),
        ) {
            Ok(count) => count > 0,
            Err(_) => false,
        };
        if has_playlist_tracks {
            tx.execute(
                "DELETE FROM playlist_tracks WHERE track_id = ?1",
                params![track_id],
            )?;
        }

        // Cleanly remove referencing rows from history
        tx.execute(
            "DELETE FROM history WHERE track_id = ?1",
            params![track_id],
        )?;

        // Delete the track itself from tracks table
        tx.execute(
            "DELETE FROM tracks WHERE id = ?1",
            params![track_id],
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Automatically relocate local tracks whose files were moved on disk.
    ///
    /// When a user moves their music folder or project directory, existing track records in the database
    /// point to old file paths that no longer exist, but the physical audio files exist under one of the
    /// currently configured root directories.
    ///
    /// This method:
    /// 1. Finds all missing local tracks whose drive/volume is mounted.
    /// 2. For each missing track, checks if the audio file exists in `configured_roots`:
    ///    - First checks direct relative subpath (e.g. `root.join(relative_path)`).
    ///    - Fallback: searches files in active roots matching filename (case-insensitive on Windows).
    /// 3. If a matching existing file is found on disk:
    ///    - If a duplicate track already exists in `tracks` for that new path (e.g. from a recent scan):
    ///      Merges them cleanly:
    ///      - Retains the original track ID (preserving playlist entries, play count, favorites, history).
    ///      - Updates path, folder, and audio metadata to the new location.
    ///      - Re-links any playlist items pointing to the duplicate track ID to the original track ID.
    ///      - Deletes the duplicate track row.
    ///    - If no track row exists for that new path yet:
    ///      Updates the existing track row's `path` and `folder` to the new location.
    ///
    /// Returns the number of relocated/healed tracks.
    pub fn relocate_missing_tracks(
        &self,
        configured_roots: &[std::path::PathBuf],
    ) -> Result<usize> {
        let active_roots: Vec<&std::path::PathBuf> = configured_roots
            .iter()
            .filter(|r| r.exists() && r.is_dir())
            .collect();

        if active_roots.is_empty() {
            return Ok(0);
        }

        let local_tracks: Vec<(i64, String, String, String, String, i64, bool)> = {
            let conn = self.lock_conn();
            let mut stmt = conn.prepare(
                "SELECT id, path, folder, title, artist, play_count, favorite FROM tracks WHERE source = 'local'",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get::<_, i32>(6)? != 0,
                ))
            })?;
            let mut list = Vec::new();
            for item in rows.flatten() {
                list.push(item);
            }
            list
        };

        let mut missing_tracks = Vec::new();
        let mut existing_paths_to_id: std::collections::HashMap<String, (i64, i64, bool)> =
            std::collections::HashMap::new();

        for (id, path, folder, title, artist, play_count, fav) in local_tracks {
            // NEVER relocate or touch stream tracks
            if path.starts_with("http://")
                || path.starts_with("https://")
                || path.starts_with("spotify:")
                || path.starts_with("youtube:")
                || path.starts_with("stream:")
            {
                continue;
            }

            let p = std::path::Path::new(&path);
            if p.exists() {
                let norm = if cfg!(target_os = "windows") {
                    path.replace('/', "\\").to_lowercase()
                } else {
                    path.clone()
                };
                existing_paths_to_id.insert(norm, (id, play_count, fav));
            } else if is_volume_mounted(p) {
                missing_tracks.push((id, path, folder, title, artist, play_count, fav));
            }
        }

        if missing_tracks.is_empty() {
            return Ok(0);
        }

        // Fast disk file index of active roots by filename
        let mut disk_files_by_filename: std::collections::HashMap<String, Vec<std::path::PathBuf>> =
            std::collections::HashMap::new();

        for root in &active_roots {
            for entry in walkdir::WalkDir::new(root)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                let p = entry.path();
                if p.is_file() {
                    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                        let ext_lower = ext.to_lowercase();
                        if crate::library::scanner::AUDIO_EXTENSIONS.contains(&ext_lower.as_str()) {
                            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                                let key = fname.to_lowercase();
                                disk_files_by_filename
                                    .entry(key)
                                    .or_default()
                                    .push(p.to_path_buf());
                            }
                        }
                    }
                }
            }
        }

        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        let mut relocated_count = 0;

        {
            let mut stmt_update_track = tx.prepare(
                "UPDATE tracks SET path = ?1, folder = ?2, play_count = MAX(play_count, ?3), favorite = MAX(favorite, ?4) WHERE id = ?5",
            )?;
            let mut stmt_delete_track = tx.prepare("DELETE FROM tracks WHERE id = ?1")?;
            let mut stmt_relink_playlist_items = tx.prepare(
                "UPDATE OR IGNORE playlist_items SET track_id = ?1 WHERE track_id = ?2",
            )?;
            let mut stmt_clean_playlist_items = tx.prepare(
                "DELETE FROM playlist_items WHERE track_id = ?1",
            )?;
            let mut stmt_relink_history = tx.prepare(
                "UPDATE history SET track_id = ?1 WHERE track_id = ?2",
            )?;

            // Optional playlist_tracks table
            let has_playlist_tracks: bool = match tx.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='playlist_tracks'",
                [],
                |row| row.get::<_, i64>(0),
            ) {
                Ok(count) => count > 0,
                Err(_) => false,
            };

            for (old_id, old_path_str, old_folder_str, _title, _artist, old_play_count, old_fav) in missing_tracks {
                let old_path = std::path::Path::new(&old_path_str);
                let Some(fname) = old_path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };

                // Look up matching files by filename in active roots
                let key = fname.to_lowercase();
                let Some(candidates) = disk_files_by_filename.get(&key) else {
                    continue;
                };

                // Pick the best candidate:
                // If multiple candidates, pick the one whose parent folder matches the old parent folder
                let candidate = if candidates.len() == 1 {
                    &candidates[0]
                } else {
                    let old_parent_name = old_path
                        .parent()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .map(|s| s.to_lowercase());
                    candidates
                        .iter()
                        .find(|c| {
                            if let Some(ref opn) = old_parent_name {
                                c.parent()
                                    .and_then(|p| p.file_name())
                                    .and_then(|n| n.to_str())
                                    .map(|s| s.to_lowercase() == *opn)
                                    .unwrap_or(false)
                            } else {
                                false
                            }
                        })
                        .unwrap_or(&candidates[0])
                };

                let new_path_str = candidate.to_string_lossy().to_string();
                let new_folder_str = candidate
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| old_folder_str.clone());

                let norm_new = if cfg!(target_os = "windows") {
                    new_path_str.replace('/', "\\").to_lowercase()
                } else {
                    new_path_str.clone()
                };

                if let Some((dup_id, dup_play_count, dup_fav)) = existing_paths_to_id.remove(&norm_new) {
                    if dup_id != old_id {
                        // Duplicate track row was already created by scanner for the new path!
                        // Merge duplicate into old_id (so old_id keeps its playlist items and history)
                        let combined_play_count = old_play_count.max(dup_play_count);
                        let combined_fav = if old_fav || dup_fav { 1 } else { 0 };

                        // 1. Re-link playlist items
                        stmt_relink_playlist_items.execute(params![old_id, dup_id])?;
                        stmt_clean_playlist_items.execute(params![dup_id])?;

                        if has_playlist_tracks {
                            tx.execute(
                                "UPDATE OR IGNORE playlist_tracks SET track_id = ?1 WHERE track_id = ?2",
                                params![old_id, dup_id],
                            )?;
                            tx.execute(
                                "DELETE FROM playlist_tracks WHERE track_id = ?1",
                                params![dup_id],
                            )?;
                        }

                        // 2. Re-link history
                        stmt_relink_history.execute(params![old_id, dup_id])?;

                        // 3. Delete duplicate track from tracks
                        stmt_delete_track.execute(params![dup_id])?;

                        // 4. Update original track to the new path
                        stmt_update_track.execute(params![
                            new_path_str,
                            new_folder_str,
                            combined_play_count,
                            combined_fav,
                            old_id,
                        ])?;

                        relocated_count += 1;
                        continue;
                    }
                }

                // No duplicate row exists: simply update the track's path and folder
                stmt_update_track.execute(params![
                    new_path_str,
                    new_folder_str,
                    old_play_count,
                    if old_fav { 1 } else { 0 },
                    old_id,
                ])?;
                relocated_count += 1;
            }
        }

        tx.commit()?;
        Ok(relocated_count)
    }

    /// Prune tracks belonging to a folder that was removed from library configuration.
    /// Tracks that also fall under any `remaining_roots` are retained.
    pub fn prune_tracks_in_folder(
        &self,
        folder_path: &str,
        remaining_roots: &[std::path::PathBuf],
    ) -> Result<usize> {
        let folder_p = std::path::Path::new(folder_path);
        let candidates: Vec<(i64, String)> = {
            let conn = self.lock_conn();
            let mut stmt = conn.prepare("SELECT id, path FROM tracks WHERE source = 'local'")?;
            let rows = stmt.query_map([], |row| {
                let id: i64 = row.get(0)?;
                let path: String = row.get(1)?;
                Ok((id, path))
            })?;
            let mut list = Vec::new();
            for item in rows.flatten() {
                list.push(item);
            }
            list
        };

        let mut to_delete = Vec::new();
        for (id, path) in candidates {
            let p = std::path::Path::new(&path);
            if is_path_under_root(p, folder_p) {
                // Ensure it does not belong to any remaining configured root
                let under_other = remaining_roots.iter().any(|r| is_path_under_root(p, r));
                if !under_other {
                    to_delete.push(id);
                }
            }
        }

        let count = to_delete.len();
        for id in to_delete {
            self.delete_track(id)?;
        }
        Ok(count)
    }

    /// Return a map of `path -> filesize` for all local tracks currently in the library,
    /// used by incremental folder scans to skip unchanged files.
    pub fn get_local_track_paths_and_sizes(&self) -> Result<std::collections::HashMap<String, u64>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT path, COALESCE(filesize, 0) FROM tracks WHERE COALESCE(source, 'local') = 'local'",
        )?;
        let rows = stmt.query_map([], |row| {
            let path: String = row.get(0)?;
            let size: i64 = row.get(1)?;
            Ok((path, size.max(0) as u64))
        })?;
        let mut map = std::collections::HashMap::new();
        for pair in rows.flatten() {
            map.insert(pair.0, pair.1);
        }
        Ok(map)
    }

    /// Prune missing local audio files from the database.
    ///
    /// Rules:
    /// 1. Only checks local tracks (`source = 'local'`).
    /// 2. NEVER prunes remote or stream tracks (skips any path starting with http://, https://,
    ///    spotify:, youtube:, stream:, or where source != 'local').
    /// 3. Checks volume existence: if the drive or volume containing the track is unmounted,
    ///    never prunes the track.
    /// 4. Checks parent root existence: verifies whether the track belongs to any configured root
    ///    folder in `configured_roots`.
    /// 5. If the configured root folder containing the track does NOT exist on disk (e.g. unplugged
    ///    external drive or unmounted share), does NOT prune that track!
    /// 6. Only if the configured root folder exists on disk, checks `!Path::new(&track.path).exists()`.
    /// 7. If the root exists but the file is missing on disk, deletes the track via `self.delete_track(id)`
    ///    and records its ID.
    ///
    /// Returns the list of deleted track IDs.
    pub fn prune_missing_local_tracks(
        &self,
        configured_roots: &[std::path::PathBuf],
    ) -> Result<Vec<i64>> {
        if configured_roots.is_empty() {
            return Ok(Vec::new());
        }

        let local_tracks: Vec<(i64, String)> = {
            let conn = self.lock_conn();
            let mut stmt = conn.prepare("SELECT id, path FROM tracks WHERE source = 'local'")?;
            let rows = stmt.query_map([], |row| {
                let id: i64 = row.get(0)?;
                let path: String = row.get(1)?;
                Ok((id, path))
            })?;
            let mut list = Vec::new();
            for pair in rows.flatten() {
                list.push(pair);
            }
            list
        };

        let mut pruned_ids = Vec::new();

        for (id, path) in local_tracks {
            // NEVER prune remote/stream tracks
            if path.starts_with("http://")
                || path.starts_with("https://")
                || path.starts_with("spotify:")
                || path.starts_with("youtube:")
                || path.starts_with("stream:")
            {
                continue;
            }

            let track_p = std::path::Path::new(&path);

            // If the drive/volume containing the track is unmounted, NEVER prune
            if !is_volume_mounted(track_p) {
                continue;
            }

            // Find configured root(s) containing this track
            let containing_roots: Vec<&std::path::PathBuf> = configured_roots
                .iter()
                .filter(|root| is_path_under_root(track_p, root))
                .collect();

            if containing_roots.is_empty() {
                // Track does not belong to any configured root folder -> DO NOT prune
                continue;
            }

            // If the configured root folder containing the track does NOT exist on disk, DO NOT prune!
            if containing_roots.iter().any(|root| !root.exists()) {
                continue;
            }

            // Only if the configured root folder exists on disk, check if the file is missing
            if !track_p.exists() {
                pruned_ids.push(id);
            }
        }

        if !pruned_ids.is_empty() {
            let mut conn = self.lock_conn();
            let tx = conn.transaction()?;
            let has_playlist_tracks: bool = match tx.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='playlist_tracks'",
                [],
                |row| row.get::<_, i64>(0),
            ) {
                Ok(count) => count > 0,
                Err(_) => false,
            };
            {
                let mut del_pl_items = tx.prepare("DELETE FROM playlist_items WHERE track_id = ?1")?;
                let mut del_pl_tracks = if has_playlist_tracks {
                    Some(tx.prepare("DELETE FROM playlist_tracks WHERE track_id = ?1")?)
                } else {
                    None
                };
                let mut del_history = tx.prepare("DELETE FROM history WHERE track_id = ?1")?;
                let mut del_track = tx.prepare("DELETE FROM tracks WHERE id = ?1")?;

                for &id in &pruned_ids {
                    del_pl_items.execute(params![id])?;
                    if let Some(ref mut stmt) = del_pl_tracks {
                        stmt.execute(params![id])?;
                    }
                    del_history.execute(params![id])?;
                    del_track.execute(params![id])?;
                }
            }
            tx.commit()?;
        }

        Ok(pruned_ids)
    }
}

/// Check if the drive or volume containing the path is mounted and accessible.
/// On Windows, checks if the drive letter or volume prefix exists (e.g. C:\).
pub fn is_volume_mounted(path: &std::path::Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::path::Component;
        for comp in path.components() {
            if let Component::Prefix(prefix) = comp {
                let drive_str = format!("{}\\", prefix.as_os_str().to_string_lossy());
                return std::path::Path::new(&drive_str).exists();
            }
        }
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        true
    }
}

fn is_path_under_root(track_path: &std::path::Path, root: &std::path::Path) -> bool {
    if track_path.starts_with(root) {
        return true;
    }

    let track_str = track_path.to_string_lossy().replace('/', "\\");
    let root_str = root.to_string_lossy().replace('/', "\\");
    let root_trimmed = root_str.trim_end_matches('\\');

    if root_trimmed.is_empty() {
        return false;
    }

    if cfg!(target_os = "windows") {
        let track_lower = track_str.to_lowercase();
        let root_lower = root_trimmed.to_lowercase();

        if track_lower == root_lower {
            return true;
        }

        let prefix = format!("{root_lower}\\");
        if track_lower.starts_with(&prefix) {
            return true;
        }
    } else {
        let track_unix = track_path.to_string_lossy();
        let root_unix = root.to_string_lossy();
        let root_trimmed = root_unix.trim_end_matches('/');

        if root_trimmed.is_empty() {
            return false;
        }

        if track_unix == root_trimmed {
            return true;
        }

        let prefix = format!("{root_trimmed}/");
        if track_unix.starts_with(&prefix) {
            return true;
        }
    }

    false
}

/// Cached stream match entry returned by TTL-aware provider-key lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamMatchCacheEntry {
    pub provider_key: String,
    pub youtube_id: String,
    pub matched_title: String,
    pub channel: String,
    pub duration_secs: i64,
    pub updated_at: i64,
}

/// Cached stream match pairing record stored in SQLite.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StreamMatchRecord {
    pub spotify_id: String,
    pub youtube_video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_secs: f64,
    pub updated_at: f64,
}

/// Persisted manual stream version override stored in `stream_version_overrides`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamVersionOverride {
    pub track_key: String,
    pub source_id: String,
    pub title: String,
    pub channel: String,
    pub duration_sec: Option<i64>,
    pub updated_at: i64,
}

/// Persisted download job row stored in `download_jobs`.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadJobRecord {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<i64>,
    pub source_url: Option<String>,
    pub provider_key: Option<String>,
    pub cover_url: Option<String>,
    pub format: String,
    pub status: String,
    pub output_path: Option<String>,
    pub error_msg: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Persisted global search history item stored in `recent_searches`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentSearchRecord {
    pub id: i64,
    pub kind: String,
    pub item_key: String,
    pub title: String,
    pub subtitle: String,
    pub cover_ref: Option<String>,
    pub source: String,
    pub updated_at: i64,
}

fn map_download_job_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadJobRecord> {
    Ok(DownloadJobRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        artist: row.get(2)?,
        album: row.get(3)?,
        duration_secs: row.get(4)?,
        source_url: row.get(5)?,
        provider_key: row.get(6)?,
        cover_url: row.get(7)?,
        format: row.get(8)?,
        status: row.get(9)?,
        output_path: row.get(10)?,
        error_msg: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

impl Database {
    /// Insert or update a persisted download job row.
    pub fn upsert_download_job(&self, rec: &DownloadJobRecord) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO download_jobs (
                id, title, artist, album, duration_secs, source_url, provider_key,
                cover_url, format, status, output_path, error_msg, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                album = excluded.album,
                duration_secs = excluded.duration_secs,
                source_url = excluded.source_url,
                provider_key = excluded.provider_key,
                cover_url = excluded.cover_url,
                format = excluded.format,
                status = excluded.status,
                output_path = excluded.output_path,
                error_msg = excluded.error_msg,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.title,
                rec.artist,
                rec.album,
                rec.duration_secs,
                rec.source_url,
                rec.provider_key,
                rec.cover_url,
                rec.format,
                rec.status,
                rec.output_path,
                rec.error_msg,
                rec.created_at,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Persist a lightweight status transition on an existing `download_jobs` row.
    pub fn update_download_job_status(
        &self,
        id: &str,
        status: &str,
        output_path: Option<&str>,
        error_msg: Option<&str>,
    ) -> Result<()> {
        let now = now_unix_i64();
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE download_jobs
             SET status = ?1,
                 output_path = COALESCE(?2, output_path),
                 error_msg = ?3,
                 updated_at = ?4
             WHERE id = ?5",
            params![status, output_path, error_msg, now, id],
        )?;
        Ok(())
    }

    /// Startup recovery:
    /// 1. Reset any interrupted `'downloading'` rows back to `'queued'`.
    /// 2. Return `(queued_rows, history_rows)` where `queued_rows` omits `'canceled'`
    ///    and `history_rows` holds up to the latest 200 `'completed'` / `'failed'` rows.
    pub fn recover_interrupted_download_jobs(
        &self,
    ) -> Result<(Vec<DownloadJobRecord>, Vec<DownloadJobRecord>)> {
        let now = now_unix_i64();
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE download_jobs
             SET status = 'queued', error_msg = NULL, updated_at = ?1
             WHERE status = 'downloading'",
            params![now],
        )?;

        let mut q_stmt = conn.prepare(
            "SELECT id, title, artist, album, duration_secs, source_url, provider_key,
                    cover_url, format, status, output_path, error_msg, created_at, updated_at
             FROM download_jobs
             WHERE status = 'queued'
             ORDER BY created_at ASC, id ASC",
        )?;
        let queued = q_stmt
            .query_map([], map_download_job_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut h_stmt = conn.prepare(
            "SELECT id, title, artist, album, duration_secs, source_url, provider_key,
                    cover_url, format, status, output_path, error_msg, created_at, updated_at
             FROM download_jobs
             WHERE status IN ('completed', 'failed')
             ORDER BY updated_at DESC, created_at DESC
             LIMIT 200",
        )?;
        let history = h_stmt
            .query_map([], map_download_job_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok((queued, history))
    }

    /// Clear completed rows from `download_jobs` while keeping active/failed/canceled rows intact.
    pub fn clear_completed_download_jobs(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let count = conn.execute(
            "DELETE FROM download_jobs WHERE status = 'completed'",
            [],
        )?;
        Ok(count)
    }

    /// Clear all finished (`completed`, `failed`, `canceled`) rows while preserving active (`queued`, `downloading`) jobs.
    pub fn clear_finished_download_jobs(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let count = conn.execute(
            "DELETE FROM download_jobs WHERE status IN ('completed', 'failed', 'canceled')",
            [],
        )?;
        Ok(count)
    }

    /// List `(provider_key, output_path)` for all completed downloads to feed library saved detection.
    pub fn list_completed_download_provider_keys(&self) -> Result<Vec<(String, Option<String>)>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT provider_key, output_path
             FROM download_jobs
             WHERE status = 'completed' AND provider_key IS NOT NULL AND provider_key != ''",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Return the most recent global search selections ordered newest-first.
    pub fn list_recent_searches(&self, limit: usize) -> Result<Vec<RecentSearchRecord>> {
        let conn = self.lock_conn();
        let lim = (limit.max(1)) as i64;
        let mut stmt = conn.prepare(
            "SELECT id, kind, item_key, title, subtitle, cover_ref, source, updated_at
             FROM recent_searches
             ORDER BY updated_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![lim], |row| {
                Ok(RecentSearchRecord {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    item_key: row.get(2)?,
                    title: row.get(3)?,
                    subtitle: row.get(4)?,
                    cover_ref: row.get(5)?,
                    source: row.get(6)?,
                    updated_at: row.get(7)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Insert or bump an entry in `recent_searches` cleanly on `(kind, item_key)` conflict.
    pub fn upsert_recent_search(
        &self,
        kind: &str,
        item_key: &str,
        title: &str,
        subtitle: &str,
        cover_ref: Option<&str>,
        source: &str,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let prev_max: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(updated_at), 0) FROM recent_searches",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ts = now_unix_i64().max(prev_max.saturating_add(1));
        conn.execute(
            "INSERT INTO recent_searches (kind, item_key, title, subtitle, cover_ref, source, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(kind, item_key) DO UPDATE SET
                title = excluded.title,
                subtitle = excluded.subtitle,
                cover_ref = excluded.cover_ref,
                source = excluded.source,
                updated_at = excluded.updated_at",
            params![kind, item_key, title, subtitle, cover_ref, source, ts],
        )?;
        Ok(())
    }

    /// Delete a single entry from `recent_searches` by primary key.
    pub fn remove_recent_search(&self, id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM recent_searches WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Remove all entries from `recent_searches`.
    pub fn clear_recent_searches(&self) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM recent_searches", [])?;
        Ok(())
    }
}

pub fn playlist_covers_dir() -> std::path::PathBuf {
    crate::config::app_data_dir().join("playlist_covers")
}

pub fn delete_playlist_cover_files(covers_dir: &std::path::Path, playlist_id: i64) {
    for ext in ["png", "jpg", "jpeg", "webp"] {
        let candidate = covers_dir.join(format!("{playlist_id}.{ext}"));
        let _ = std::fs::remove_file(candidate);
    }
}

pub fn save_playlist_cover_to_dir(
    covers_dir: &std::path::Path,
    playlist_id: i64,
    source_image: &std::path::Path,
) -> std::result::Result<std::path::PathBuf, String> {
    let raw = std::fs::read(source_image).map_err(|e| format!("Failed to read image: {e}"))?;
    let dyn_img =
        image::load_from_memory(&raw).map_err(|e| format!("Unsupported or corrupt image: {e}"))?;
    std::fs::create_dir_all(covers_dir)
        .map_err(|e| format!("Failed to create cover directory: {e}"))?;

    let ext = source_image
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let max_dim = 1024_u32;
    let needs_resize = dyn_img.width() > max_dim || dyn_img.height() > max_dim;

    let (dest_ext, tmp_path) =
        if !needs_resize && matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
            let dest_ext = if ext == "jpeg" { "jpg" } else { ext.as_str() };
            let tmp = covers_dir.join(format!("{playlist_id}.tmp.{dest_ext}"));
            std::fs::write(&tmp, &raw)
                .map_err(|e| format!("Failed to store cover image: {e}"))?;
            (dest_ext, tmp)
        } else {
            let resized = if needs_resize {
                dyn_img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
            } else {
                dyn_img
            };
            let tmp = covers_dir.join(format!("{playlist_id}.tmp.png"));
            resized
                .save_with_format(&tmp, image::ImageFormat::Png)
                .map_err(|e| format!("Failed to save normalized cover: {e}"))?;
            ("png", tmp)
        };

    let dest = covers_dir.join(format!("{playlist_id}.{dest_ext}"));
    // Replace destination atomically after temp write succeeds so failed writes keep the old cover.
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }
    std::fs::rename(&tmp_path, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("Failed to finalize cover image: {e}")
    })?;

    for other_ext in ["png", "jpg", "jpeg", "webp"] {
        if other_ext != dest_ext {
            let stale = covers_dir.join(format!("{playlist_id}.{other_ext}"));
            if stale.exists() {
                let _ = std::fs::remove_file(stale);
            }
        }
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_track(path: &str, title: &str, artist: &str, duration: f64) -> Track {
        Track {
            id: 0,
            path: path.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            album: "Test Album".to_string(),
            album_artist: artist.to_string(),
            genre: "Electronic".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: duration,
            bitrate_kbps: 1411,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 10_000_000,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_top_played_tracks_ordering() -> Result<()> {
        let db = Database::open_in_memory()?;
        let id1 = db.upsert_track(&dummy_track("track1.flac", "Track 1", "Artist A", 180.0))?;
        let id2 = db.upsert_track(&dummy_track("track2.flac", "Track 2", "Artist B", 200.0))?;
        let id3 = db.upsert_track(&dummy_track("track3.flac", "Track 3", "Artist C", 220.0))?;

        db.set_track_play_count(id1, 5)?;
        db.set_track_play_count(id2, 25)?;
        db.set_track_play_count(id3, 12)?;

        let top = db.get_top_played_tracks(2)?;
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].id, id2);
        assert_eq!(top[0].play_count, 25);
        assert_eq!(top[1].id, id3);
        assert_eq!(top[1].play_count, 12);

        // Test alias get_top_played
        let top_alias = db.get_top_played(2)?;
        assert_eq!(top_alias.len(), 2);
        assert_eq!(top_alias[0].id, id2);
        Ok(())
    }

    #[test]
    fn test_recently_added_tracks_ordering() -> Result<()> {
        let db = Database::open_in_memory()?;
        let mut t1 = dummy_track("track1.flac", "Track 1", "Artist A", 180.0);
        t1.added_at = 1_700_000_100.0;
        let id1 = db.upsert_track(&t1)?;

        let mut t2 = dummy_track("track2.flac", "Track 2", "Artist B", 200.0);
        t2.added_at = 1_700_000_200.0;
        let id2 = db.upsert_track(&t2)?;

        let mut t3 = dummy_track("track3.flac", "Track 3", "Artist C", 220.0);
        t3.added_at = 1_700_000_300.0;
        let id3 = db.upsert_track(&t3)?;

        // Routine rescan with added_at = 0.0 must preserve original added_at timestamp
        let mut rescan_t1 = dummy_track("track1.flac", "Track 1 Updated", "Artist A", 180.0);
        rescan_t1.added_at = 0.0;
        db.upsert_tracks_batch(&[rescan_t1])?;
        let reloaded_t1 = db.get_track_by_id(id1)?.expect("t1 exists");
        assert_eq!(reloaded_t1.title, "Track 1 Updated");
        assert_eq!(reloaded_t1.added_at, 1_700_000_100.0);

        // First insert without added_at sets a current non-zero timestamp
        let t4 = dummy_track("track4.flac", "Track 4", "Artist D", 210.0);
        let id4 = db.upsert_track(&t4)?;
        let reloaded_t4 = db.get_track_by_id(id4)?.expect("t4 exists");
        assert!(reloaded_t4.added_at > 1_700_000_300.0);

        // get_recently_added, get_recently_added_tracks, and get_smart_recently_added all match
        let expected_ids = [id4, id3, id2, id1];
        let canonical: Vec<i64> = db.get_recently_added(4)?.into_iter().map(|t| t.id).collect();
        let alias_tracks: Vec<i64> = db.get_recently_added_tracks(4)?.into_iter().map(|t| t.id).collect();
        let smart: Vec<i64> = db.get_smart_recently_added(4)?.into_iter().map(|t| t.id).collect();
        assert_eq!(canonical, expected_ids);
        assert_eq!(alias_tracks, expected_ids);
        assert_eq!(smart, expected_ids);
        Ok(())
    }

    #[test]
    fn test_most_recent_or_first_track() -> Result<()> {
        let db = Database::open_in_memory()?;

        // Empty DB returns None
        assert!(db.get_most_recent_or_first_track().is_none());

        // Insert tracks
        let id1 = db.upsert_track(&dummy_track("track1.flac", "First Track", "Artist A", 180.0))?;
        let id2 = db.upsert_track(&dummy_track("track2.flac", "Second Track", "Artist B", 200.0))?;

        // No history yet -> returns first track (id1)
        let first = db.get_most_recent_or_first_track();
        assert!(first.is_some());
        assert_eq!(first.unwrap().id, id1);

        // Play track 2 (adds to history)
        db.increment_play_count(id2)?;

        // Now most recent track from history should be id2
        let recent = db.get_most_recent_or_first_track();
        assert!(recent.is_some());
        assert_eq!(recent.unwrap().id, id2);

        Ok(())
    }

    #[test]
    fn test_total_listening_hours_calculation() -> Result<()> {
        let db = Database::open_in_memory()?;

        // Empty database returns 0.0
        assert_eq!(db.get_total_listening_hours(), 0.0);
        assert_eq!(db.total_listening_time_hours(), 0.0);

        // Add a track with duration 3600s, 0 plays
        let id1 = db.upsert_track(&dummy_track("track1.flac", "Track 1", "Artist", 3600.0))?;

        // Tracks exist but 0 plays -> returns minimum 0.1
        assert_eq!(db.get_total_listening_hours(), 0.1);
        assert_eq!(db.total_listening_time_hours(), 0.1);

        // Set play_count to 2 -> 7200 seconds = 2.0 hours
        db.set_track_play_count(id1, 2)?;
        let hours = db.get_total_listening_hours();
        assert!((hours - 2.0).abs() < 1e-4);
        assert!((db.total_listening_time_hours() - 2.0).abs() < 1e-4);

        Ok(())
    }

    #[test]
    fn test_stream_cache_crud() -> Result<()> {
        let db = Database::open_in_memory()?;
        let key = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";

        // Initially empty
        assert_eq!(db.get_stream_cache(key)?, None);

        // Insert
        let payload = r#"{"id":"4cOdK2wGLETKBW3PvgPWqT","title":"Never Gonna Give You Up"}"#;
        db.set_stream_cache(key, "spotify", "track", payload)?;
        assert_eq!(db.get_stream_cache(key)?, Some(payload.to_string()));

        // Update
        let updated = r#"{"id":"4cOdK2wGLETKBW3PvgPWqT","title":"Updated Title"}"#;
        db.set_stream_cache(key, "spotify", "track", updated)?;
        assert_eq!(db.get_stream_cache(key)?, Some(updated.to_string()));

        // Delete single
        db.delete_stream_cache(key)?;
        assert_eq!(db.get_stream_cache(key)?, None);

        // Clear all
        db.set_stream_cache("k1", "spotify", "album", "data1")?;
        db.set_stream_cache("k2", "spotify", "playlist", "data2")?;
        assert_eq!(db.get_stream_cache("k1")?, Some("data1".to_string()));
        assert_eq!(db.get_stream_cache("k2")?, Some("data2".to_string()));
        db.clear_stream_cache()?;
        assert_eq!(db.get_stream_cache("k1")?, None);
        assert_eq!(db.get_stream_cache("k2")?, None);

        Ok(())
    }

    #[test]
    fn test_stream_match_cache_crud() -> Result<()> {
        let db = Database::open_in_memory()?;
        let spotify_id = "4cOdK2wGLETKBW3PvgPWqT";

        // Initially empty
        assert_eq!(db.get_stream_match(spotify_id)?, None);

        // Insert match
        db.set_stream_match(
            spotify_id,
            "dQw4w9WgXcQ",
            "Rick Astley - Never Gonna Give You Up (Official Music Video)",
            "Rick Astley",
            213.0,
        )?;

        let record = db.get_stream_match(spotify_id)?.expect("match record present");
        assert_eq!(record.spotify_id, spotify_id);
        assert_eq!(record.youtube_video_id, "dQw4w9WgXcQ");
        assert_eq!(record.title, "Rick Astley - Never Gonna Give You Up (Official Music Video)");
        assert_eq!(record.channel, "Rick Astley");
        assert_eq!(record.duration_secs, 213.0);
        assert!(record.updated_at > 0.0);

        // Update match (e.g. user selected alternative match)
        db.set_stream_match(
            spotify_id,
            "alternative_vid_id",
            "Never Gonna Give You Up (Remastered)",
            "Rick Astley Official",
            214.0,
        )?;
        let updated = db.get_stream_match(spotify_id)?.expect("updated record");
        assert_eq!(updated.youtube_video_id, "alternative_vid_id");
        assert_eq!(updated.title, "Never Gonna Give You Up (Remastered)");

        // Delete single
        db.delete_stream_match(spotify_id)?;
        assert_eq!(db.get_stream_match(spotify_id)?, None);

        // Clear all
        db.set_stream_match("s1", "yt1", "Title 1", "Artist 1", 100.0)?;
        db.set_stream_match("s2", "yt2", "Title 2", "Artist 2", 200.0)?;
        assert!(db.get_stream_match("s1")?.is_some());
        assert!(db.get_stream_match("s2")?.is_some());
        db.clear_stream_match_cache()?;
        assert_eq!(db.get_stream_match("s1")?, None);
        assert_eq!(db.get_stream_match("s2")?, None);

        Ok(())
    }

    #[test]
    fn test_legacy_stream_match_cache_migration_preserves_rows() -> Result<()> {
        let temp = tempfile::TempDir::new().expect("create temp dir");
        let db_path = temp.path().join("legacy_library.db");

        {
            let conn = Connection::open(&db_path)?;
            conn.execute_batch(
                "CREATE TABLE stream_match_cache (
                    spotify_id TEXT PRIMARY KEY,
                    youtube_video_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    channel TEXT NOT NULL,
                    duration_secs REAL NOT NULL,
                    updated_at REAL NOT NULL
                );
                CREATE INDEX ix_stream_match_cache_spotify ON stream_match_cache(spotify_id);
                INSERT INTO stream_match_cache (spotify_id, youtube_video_id, title, channel, duration_secs, updated_at)
                VALUES ('legacy_sp_1', 'yt_legacy_1', 'Legacy Song', 'Artist - Topic', 205.0, 1700000000.0);",
            )?;
        }

        // First open migrates spotify_id -> provider_key without failing on legacy index
        let db = Database::open_at(&db_path)?;
        let entry = db
            .get_cached_stream_match("legacy_sp_1", None)?
            .expect("legacy row preserved after migration");
        assert_eq!(entry.provider_key, "legacy_sp_1");
        assert_eq!(entry.youtube_id, "yt_legacy_1");
        assert_eq!(entry.matched_title, "Legacy Song");
        assert_eq!(entry.channel, "Artist - Topic");
        assert_eq!(entry.duration_secs, 205);

        let legacy_compat = db
            .get_stream_match("legacy_sp_1")?
            .expect("legacy getter works post-migration");
        assert_eq!(legacy_compat.spotify_id, "legacy_sp_1");

        // Verify column rename and idempotent second open
        {
            let conn = db.lock_conn();
            let mut stmt = conn.prepare("PRAGMA table_info(stream_match_cache)")?;
            let cols: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .filter_map(|r| r.ok())
                .collect();
            assert!(cols.iter().any(|c| c == "provider_key"));
            assert!(!cols.iter().any(|c| c == "spotify_id"));
        }
        drop(db);

        let db_reopened = Database::open_at(&db_path)?;
        assert!(db_reopened.get_cached_stream_match("legacy_sp_1", None)?.is_some());

        Ok(())
    }

    #[test]
    fn test_stream_match_cache_ttl_and_invalidate_round_trip() -> Result<()> {
        let temp = tempfile::TempDir::new().expect("create temp dir");
        let db_path = temp.path().join("ttl_library.db");
        let db = Database::open_at(&db_path)?;

        let key = "deezer:123456";
        db.upsert_stream_match(key, "yt_123", "Sample Title", "Sample - Topic", 198.4)?;

        let fresh = db
            .get_cached_stream_match(key, Some(DEFAULT_STREAM_MATCH_TTL_SECS))?
            .expect("fresh entry must be returned");
        assert_eq!(fresh.provider_key, key);
        assert_eq!(fresh.youtube_id, "yt_123");
        assert_eq!(fresh.matched_title, "Sample Title");
        assert_eq!(fresh.channel, "Sample - Topic");
        assert_eq!(fresh.duration_secs, 198);
        assert!(fresh.updated_at > 0);

        // Backdate updated_at by 120 seconds to verify TTL expiry
        {
            let conn = db.lock_conn();
            let expired_ts = now_unix_secs() - 120.0;
            conn.execute(
                "UPDATE stream_match_cache SET updated_at = ?1 WHERE provider_key = ?2",
                params![expired_ts, key],
            )?;
        }

        assert_eq!(db.get_cached_stream_match(key, Some(60))?, None);
        assert_eq!(db.get_cached_stream_match(key, Some(0))?, None);
        assert!(db.get_cached_stream_match(key, None)?.is_some());

        db.invalidate_stream_match(key)?;
        assert_eq!(db.get_cached_stream_match(key, None)?, None);

        Ok(())
    }

    #[test]
    fn test_update_track_has_art() -> Result<()> {
        let db = Database::open_in_memory()?;
        let track = Track {
            id: 0,
            path: "C:\\music\\art_test.flac".to_string(),
            title: "Art Test Track".to_string(),
            artist: "Artist".to_string(),
            album_artist: "".to_string(),
            album: "Album".to_string(),
            genre: "".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };
        db.upsert_track(&track)?;
        let loaded = db.get_track_by_path("C:\\music\\art_test.flac")?.expect("found track");
        assert!(!loaded.has_art);

        db.update_track_has_art("C:\\music\\art_test.flac", true)?;
        let updated = db.get_track_by_path("C:\\music\\art_test.flac")?.expect("found updated track");
        assert!(updated.has_art);

        db.update_track_has_art("C:\\music\\art_test.flac", false)?;
        let reverted = db.get_track_by_path("C:\\music\\art_test.flac")?.expect("found reverted track");
        assert!(!reverted.has_art);

        Ok(())
    }

    #[test]
    fn test_genre_queries() -> Result<()> {
        let db = Database::open_in_memory()?;
        let track1 = Track {
            id: 0,
            path: "C:\\music\\t1.flac".to_string(),
            title: "Track 1".to_string(),
            artist: "Artist 1".to_string(),
            album_artist: "".to_string(),
            album: "Album 1".to_string(),
            genre: "".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };
        let track2 = Track {
            id: 0,
            path: "C:\\music\\t2.flac".to_string(),
            title: "Track 2".to_string(),
            artist: "Artist 2".to_string(),
            album_artist: "".to_string(),
            album: "Album 2".to_string(),
            genre: "Unknown".to_string(),
            year: 2024,
            track_number: 2,
            duration_secs: 200.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };
        let track3 = Track {
            id: 0,
            path: "C:\\music\\t3.flac".to_string(),
            title: "Track 3".to_string(),
            artist: "Artist 3".to_string(),
            album_artist: "".to_string(),
            album: "Album 3".to_string(),
            genre: "Rock".to_string(),
            year: 2024,
            track_number: 3,
            duration_secs: 220.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let id1 = db.upsert_track(&track1)?;
        let id2 = db.upsert_track(&track2)?;
        let id3 = db.upsert_track(&track3)?;
        assert!(id3 > 0);

        // Check missing genres
        let missing = db.get_tracks_with_missing_genre()?;
        assert_eq!(missing.len(), 2);
        assert!(missing.iter().any(|t| t.id == id1));
        assert!(missing.iter().any(|t| t.id == id2));

        // Update genre
        db.update_track_genre(id1, "Rock")?;
        db.update_track_genre(id2, "J-Pop")?;

        let missing_after = db.get_tracks_with_missing_genre()?;
        assert_eq!(missing_after.len(), 0);

        // Get genres with counts
        let counts = db.get_all_genres_with_counts()?;
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[0], ("Rock".to_string(), 2));
        assert_eq!(counts[1], ("J-Pop".to_string(), 1));

        // Get tracks by genre
        let rock_tracks = db.get_tracks_by_genre("rock")?;
        assert_eq!(rock_tracks.len(), 2);

        let jpop_tracks = db.get_tracks_by_genre("J-Pop")?;
        assert_eq!(jpop_tracks.len(), 1);
        assert_eq!(jpop_tracks[0].id, id2);

        Ok(())
    }

    #[test]
    fn test_delete_all_stream_tracks_and_count() -> Result<()> {
        let db = Database::open_in_memory()?;

        let local_track = Track {
            id: 0,
            path: "C:\\music\\local_flac.flac".to_string(),
            title: "Local Track".to_string(),
            artist: "Local Artist".to_string(),
            album_artist: "Local Artist".to_string(),
            album: "Local Album".to_string(),
            genre: "Rock".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 200.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let stream_track1 = Track {
            id: 0,
            path: "stream:spotify:track_1".to_string(),
            title: "Stream Track 1".to_string(),
            artist: "Stream Artist".to_string(),
            album_artist: "Stream Artist".to_string(),
            album: "Stream Album".to_string(),
            genre: "Pop".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 320,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };

        let stream_track2 = Track {
            id: 0,
            path: "spotify:track:track_2".to_string(),
            title: "Stream Track 2".to_string(),
            artist: "Stream Artist 2".to_string(),
            album_artist: "Stream Artist 2".to_string(),
            album: "Stream Album 2".to_string(),
            genre: "Electronic".to_string(),
            year: 2024,
            track_number: 2,
            duration_secs: 210.0,
            bitrate_kbps: 320,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };

        let local_id = db.upsert_track(&local_track)?;
        let s_id1 = db.upsert_track(&stream_track1)?;
        let s_id2 = db.upsert_track(&stream_track2)?;

        // Also add to a playlist
        let pl_id = db.create_playlist("Mix Playlist")?;
        db.add_track_to_playlist(pl_id, local_id)?;
        db.add_track_to_playlist(pl_id, s_id1)?;
        db.add_track_to_playlist(pl_id, s_id2)?;

        // Verify initial counts
        assert_eq!(db.get_stream_tracks_count()?, 2);
        let pl_tracks = db.get_playlist_tracks(pl_id)?;
        assert_eq!(pl_tracks.len(), 3);

        // Delete all stream tracks
        let deleted = db.delete_all_stream_tracks()?;
        assert_eq!(deleted, 2);

        // Verify stream tracks count is now 0
        assert_eq!(db.get_stream_tracks_count()?, 0);

        // Verify local track remains in database and playlist
        let all_tracks = db.get_all_tracks()?;
        assert_eq!(all_tracks.len(), 1);
        assert_eq!(all_tracks[0].id, local_id);
        assert_eq!(all_tracks[0].path, "C:\\music\\local_flac.flac");

        let pl_tracks_after = db.get_playlist_tracks(pl_id)?;
        assert_eq!(pl_tracks_after.len(), 1);
        assert_eq!(pl_tracks_after[0].id, local_id);

        Ok(())
    }

    #[test]
    fn test_delete_track_removes_from_playlists_and_history() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;

        // Also ensure playlist_tracks table exists to verify cascading deletion across both tables
        {
            let conn = db.lock_conn();
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS playlist_tracks (
                    playlist_id INTEGER,
                    track_id INTEGER,
                    pos INTEGER DEFAULT 0
                );"
            )?;
        }

        let track = Track {
            id: 0,
            path: "C:\\music\\track_to_delete.flac".to_string(),
            title: "Delete Me".to_string(),
            artist: "Artist".to_string(),
            album_artist: "Artist".to_string(),
            album: "Album".to_string(),
            genre: "Rock".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 200.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "C:\\music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let track_id = db.upsert_track(&track)?;

        // Add to playlist via standard db method (playlist_items)
        let pl_id = db.create_playlist("Cascade Test Playlist")?;
        db.add_track_to_playlist(pl_id, track_id)?;

        // Also add to playlist_tracks table explicitly
        {
            let conn = db.lock_conn();
            conn.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, pos) VALUES (?1, ?2, 1)",
                params![pl_id, track_id],
            )?;
        }

        // Add to history
        db.increment_play_count(track_id)?;

        // Verify initial existence
        assert_eq!(db.get_playlist_tracks(pl_id)?.len(), 1);
        assert_eq!(db.get_recent_history(10)?.len(), 1);
        assert!(db.get_track_by_id(track_id)?.is_some());

        // Perform transactional deletion
        db.delete_track(track_id)?;

        // Verify track is completely gone from tracks table
        assert!(db.get_track_by_id(track_id)?.is_none());

        // Verify removed from playlist_items
        assert_eq!(db.get_playlist_tracks(pl_id)?.len(), 0);

        // Verify removed from playlist_tracks
        {
            let conn = db.lock_conn();
            let count: i64 = conn.query_row(
                "SELECT count(*) FROM playlist_tracks WHERE track_id = ?1",
                params![track_id],
                |row| row.get(0),
            )?;
            assert_eq!(count, 0);
        }

        // Verify removed from history
        assert_eq!(db.get_recent_history(10)?.len(), 0);
        {
            let conn = db.lock_conn();
            let count: i64 = conn.query_row(
                "SELECT count(*) FROM history WHERE track_id = ?1",
                params![track_id],
                |row| row.get(0),
            )?;
            assert_eq!(count, 0);
        }

        Ok(())
    }

    #[test]
    fn test_prune_missing_local_tracks() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;

        let timestamp = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_nanos(),
            Err(_) => 0,
        };
        let temp_dir = std::env::temp_dir().join(format!("eclipse_test_prune_{timestamp}"));
        std::fs::create_dir_all(&temp_dir)?;

        let temp_file = temp_dir.join("test_song.flac");
        std::fs::write(&temp_file, b"fake flac content for pruning test")?;

        let track = Track {
            id: 0,
            path: temp_file.to_string_lossy().to_string(),
            title: "Prunable Song".to_string(),
            artist: "Artist".to_string(),
            album_artist: "Artist".to_string(),
            album: "Album".to_string(),
            genre: "Rock".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: temp_dir.to_string_lossy().to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let track_id = db.upsert_track(&track)?;
        assert!(db.get_track_by_id(track_id)?.is_some());

        // First test: file still exists, so prune should NOT delete it
        let pruned_before = db.prune_missing_local_tracks(std::slice::from_ref(&temp_dir))?;
        assert!(pruned_before.is_empty());
        assert!(db.get_track_by_id(track_id)?.is_some());

        // Delete the file from disk
        std::fs::remove_file(&temp_file)?;
        assert!(!temp_file.exists());

        // Now run pruning
        let pruned_after = db.prune_missing_local_tracks(std::slice::from_ref(&temp_dir))?;
        assert_eq!(pruned_after, vec![track_id]);

        // Assert track is gone from database
        assert!(db.get_track_by_id(track_id)?.is_none());

        // Clean up temp dir
        let _ = std::fs::remove_dir_all(&temp_dir);

        Ok(())
    }

    #[test]
    fn test_prune_never_prunes_stream_or_unmounted_drive() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;

        // 1. Create stream tracks with source = 'local' to ensure even misattributed stream paths are NEVER pruned
        let stream_track1 = Track {
            id: 0,
            path: "spotify:track:abc123456789".to_string(),
            title: "Spotify Stream".to_string(),
            artist: "Streamer".to_string(),
            album_artist: "Streamer".to_string(),
            album: "Stream Album".to_string(),
            genre: "Pop".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 180.0,
            bitrate_kbps: 320,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };

        let stream_track2 = Track {
            id: 0,
            path: "http://example.com/radio.mp3".to_string(),
            title: "HTTP Stream".to_string(),
            artist: "Radio".to_string(),
            album_artist: "Radio".to_string(),
            album: "Live".to_string(),
            genre: "Radio".to_string(),
            year: 2024,
            track_number: 2,
            duration_secs: 0.0,
            bitrate_kbps: 128,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };

        let stream_track3 = Track {
            id: 0,
            path: "youtube:video:xyz987654321".to_string(),
            title: "YouTube Video".to_string(),
            artist: "Channel".to_string(),
            album_artist: "Channel".to_string(),
            album: "Videos".to_string(),
            genre: "Soundtrack".to_string(),
            year: 2024,
            track_number: 3,
            duration_secs: 240.0,
            bitrate_kbps: 192,
            sample_rate: 44100,
            channels: 2,
            format: "STREAM".to_string(),
            file_size: 0,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: String::new(),
            added_at: 0.0,
            ..Default::default()
        };

        // 2. Track on an unmounted / non-existent root folder (e.g. unplugged external drive)
        let unmounted_root = std::path::PathBuf::from("Z:\\EclipseNonExistentDrive\\Music");
        assert!(!unmounted_root.exists(), "Root must not exist for unmounted drive test");

        let unmounted_track = Track {
            id: 0,
            path: "Z:\\EclipseNonExistentDrive\\Music\\RareTrack.flac".to_string(),
            title: "External Track".to_string(),
            artist: "Offline Artist".to_string(),
            album_artist: "Offline Artist".to_string(),
            album: "Offline Album".to_string(),
            genre: "Jazz".to_string(),
            year: 2023,
            track_number: 1,
            duration_secs: 300.0,
            bitrate_kbps: 1411,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 50000000,
            play_count: 0,
            favorite: false,
            has_art: false,
            folder: "Z:\\EclipseNonExistentDrive\\Music".to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let s1_id = db.upsert_track(&stream_track1)?;
        let s2_id = db.upsert_track(&stream_track2)?;
        let s3_id = db.upsert_track(&stream_track3)?;
        let unmounted_id = db.upsert_track(&unmounted_track)?;

        // Ensure in tracks table source='local' for these so we test the path and root check safeguards
        {
            let conn = db.lock_conn();
            conn.execute(
                "UPDATE tracks SET source = 'local' WHERE id IN (?1, ?2, ?3, ?4)",
                params![s1_id, s2_id, s3_id, unmounted_id],
            )?;
        }

        // Run pruning with unmounted root and an arbitrary empty root
        let roots = vec![unmounted_root, std::path::PathBuf::from("C:\\NonExistentFolder12345")];
        let pruned = db.prune_missing_local_tracks(&roots)?;

        // Must NEVER prune streams or tracks on unmounted/non-existent roots
        assert!(pruned.is_empty(), "Pruned list should be empty, but got {:?}", pruned);
        assert!(db.get_track_by_id(s1_id)?.is_some(), "Stream 1 must not be pruned");
        assert!(db.get_track_by_id(s2_id)?.is_some(), "Stream 2 must not be pruned");
        assert!(db.get_track_by_id(s3_id)?.is_some(), "Stream 3 must not be pruned");
        assert!(db.get_track_by_id(unmounted_id)?.is_some(), "Unmounted drive track must not be pruned");

        Ok(())
    }

    #[test]
    fn test_relocate_missing_tracks_single_and_duplicate_merge() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;
        let timestamp = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_nanos(),
            Err(_) => 0,
        };

        let temp_old = std::env::temp_dir().join(format!("eclipse_reloc_old_{timestamp}"));
        let temp_new = std::env::temp_dir().join(format!("eclipse_reloc_new_{timestamp}"));
        std::fs::create_dir_all(&temp_old)?;
        std::fs::create_dir_all(&temp_new)?;

        let old_file = temp_old.join("Marigold.flac");
        let new_file = temp_new.join("Marigold.flac");
        std::fs::write(&new_file, b"audio flac dummy content")?;

        let mut old_track = Track {
            id: 0,
            path: old_file.to_string_lossy().to_string(),
            title: "Marigold".to_string(),
            artist: "Aimyon".to_string(),
            album_artist: "Aimyon".to_string(),
            album: "Album".to_string(),
            genre: "J-Pop".to_string(),
            year: 2018,
            track_number: 1,
            duration_secs: 240.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 1024,
            play_count: 50,
            favorite: true,
            has_art: false,
            folder: temp_old.to_string_lossy().to_string(),
            added_at: 0.0,
            ..Default::default()
        };

        let old_id = db.upsert_track(&old_track)?;
        db.set_track_play_count(old_id, 50)?;
        let _ = db.toggle_favorite(old_id)?;
        old_track.id = old_id;

        // Add to playlist
        let pl_id = db.create_playlist("Favorites")?;
        db.add_track_to_playlist(pl_id, old_id)?;

        // Part 1: Relocate single missing file when no duplicate exists
        let relocated = db.relocate_missing_tracks(std::slice::from_ref(&temp_new))?;
        assert_eq!(relocated, 1);

        let healed = db.get_track_by_id(old_id)?.expect("track must still exist");
        assert_eq!(healed.path, new_file.to_string_lossy().to_string());
        assert_eq!(healed.play_count, 50);
        assert!(healed.favorite);

        let pl_tracks = db.get_playlist_tracks(pl_id)?;
        assert_eq!(pl_tracks.len(), 1);
        assert_eq!(pl_tracks[0].id, old_id);

        // Part 2: Test duplicate merge:
        // Simulate a scanner inserting a duplicate row for a second file
        let new_file2 = temp_new.join("Song2.flac");
        std::fs::write(&new_file2, b"audio flac dummy content 2")?;
        let old_file2 = temp_old.join("Song2.flac");

        let old_track2 = Track {
            id: 0,
            path: old_file2.to_string_lossy().to_string(),
            title: "Song 2".to_string(),
            artist: "Artist".to_string(),
            album_artist: "Artist".to_string(),
            album: "Album".to_string(),
            genre: "Rock".to_string(),
            year: 2020,
            track_number: 2,
            duration_secs: 180.0,
            bitrate_kbps: 1000,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 2048,
            play_count: 35,
            favorite: true,
            has_art: false,
            folder: temp_old.to_string_lossy().to_string(),
            added_at: 0.0,
            ..Default::default()
        };
        let orig_id2 = db.upsert_track(&old_track2)?;
        db.set_track_play_count(orig_id2, 35)?;
        let _ = db.toggle_favorite(orig_id2)?;
        db.add_track_to_playlist(pl_id, orig_id2)?;

        // Scanner inserted duplicate track with new path and 0 play count
        let mut dup_track = old_track2.clone();
        dup_track.id = 0;
        dup_track.path = new_file2.to_string_lossy().to_string();
        dup_track.folder = temp_new.to_string_lossy().to_string();
        dup_track.play_count = 0;
        dup_track.favorite = false;
        let dup_id = db.upsert_track(&dup_track)?;

        assert_ne!(orig_id2, dup_id);
        let relocated2 = db.relocate_missing_tracks(std::slice::from_ref(&temp_new))?;
        assert_eq!(relocated2, 1);

        // Verify duplicate row was deleted
        assert!(db.get_track_by_id(dup_id)?.is_none(), "Duplicate row must be deleted");

        // Verify original row was preserved with play_count and playlist items
        let orig_healed = db.get_track_by_id(orig_id2)?.expect("original track must exist");
        assert_eq!(orig_healed.path, new_file2.to_string_lossy().to_string());
        assert_eq!(orig_healed.play_count, 35);
        assert!(orig_healed.favorite);

        let pl_tracks2 = db.get_playlist_tracks(pl_id)?;
        assert_eq!(pl_tracks2.len(), 2);
        assert!(pl_tracks2.iter().any(|t| t.id == orig_id2));

        // Cleanup temp directories
        let _ = std::fs::remove_dir_all(&temp_old);
        let _ = std::fs::remove_dir_all(&temp_new);
        Ok(())
    }

    #[test]
    fn test_prune_tracks_in_folder() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;
        let folder_a_str = "C:\\Music\\FolderA";
        let folder_b = std::path::PathBuf::from("C:\\Music\\FolderB");

        let t1 = dummy_track("C:\\Music\\FolderA\\t1.flac", "T1", "A", 180.0);
        let t2 = dummy_track("C:\\Music\\FolderA\\Sub\\t2.flac", "T2", "A", 200.0);
        let t3 = dummy_track("C:\\Music\\FolderB\\t3.flac", "T3", "B", 220.0);

        let id1 = db.upsert_track(&t1)?;
        let id2 = db.upsert_track(&t2)?;
        let id3 = db.upsert_track(&t3)?;

        let deleted = db.prune_tracks_in_folder(folder_a_str, &[folder_b])?;
        assert_eq!(deleted, 2);

        assert!(db.get_track_by_id(id1)?.is_none());
        assert!(db.get_track_by_id(id2)?.is_none());
        assert!(db.get_track_by_id(id3)?.is_some());

        Ok(())
    }

    #[test]
    fn test_is_volume_mounted() {
        #[cfg(target_os = "windows")]
        {
            assert!(super::is_volume_mounted(std::path::Path::new("C:\\music\\sample.mp3")));
            assert!(!super::is_volume_mounted(std::path::Path::new("Z:\\nonexistent\\drive\\sample.mp3")));
        }
    }

    #[test]
    fn test_lyrics_cache_and_offset_persistence() -> Result<(), Box<dyn std::error::Error>> {
        let db = Database::open_in_memory()?;
        let key = "C:\\Music\\track.flac";

        assert_eq!(db.get_cached_lyrics(key)?, None);
        assert_eq!(db.get_track_lyrics_offset(key)?, 0);

        db.save_cached_lyrics(key, "[00:10.00] Hello", "LRCLIB")?;
        assert_eq!(
            db.get_cached_lyrics(key)?,
            Some(("[00:10.00] Hello".to_string(), "LRCLIB".to_string()))
        );

        db.save_cached_lyrics(key, "[00:10.00] Updated", "Custom")?;
        assert_eq!(
            db.get_cached_lyrics(key)?,
            Some(("[00:10.00] Updated".to_string(), "Custom".to_string()))
        );

        db.set_track_lyrics_offset(key, -500)?;
        assert_eq!(db.get_track_lyrics_offset(key)?, -500);
        db.set_track_lyrics_offset(key, 250)?;
        assert_eq!(db.get_track_lyrics_offset(key)?, 250);
        Ok(())
    }

    #[test]
    fn test_recently_played_records_reverse_chronological() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let db = Database::open_at(&dir.path().join("recent.db"))?;
        let t1 = Track {
            path: r"C:\Music\track1.flac".to_string(),
            title: "Track One".to_string(),
            ..Default::default()
        };
        let t2 = Track {
            path: r"C:\Music\track2.flac".to_string(),
            title: "Track Two".to_string(),
            ..Default::default()
        };
        let id1 = db.upsert_track(&t1)?;
        let id2 = db.upsert_track(&t2)?;

        db.increment_play_count(id1)?;
        std::thread::sleep(std::time::Duration::from_millis(15));
        db.increment_play_count(id2)?;

        let recent = db.get_smart_recently_played(10)?;
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, id2);
        assert_eq!(recent[1].id, id1);
        Ok(())
    }

    #[test]
    fn test_legacy_history_ts_column_migration() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let db_path = dir.path().join("legacy.db");
        {
            let raw = Connection::open(&db_path)?;
            raw.execute_batch(
                "CREATE TABLE tracks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    path TEXT UNIQUE NOT NULL,
                    title TEXT DEFAULT '',
                    artist TEXT DEFAULT '',
                    albumartist TEXT DEFAULT '',
                    album TEXT DEFAULT '',
                    genre TEXT DEFAULT '',
                    year INTEGER DEFAULT 0,
                    track INTEGER DEFAULT 0,
                    duration REAL DEFAULT 0.0,
                    bitrate INTEGER DEFAULT 0,
                    samplerate INTEGER DEFAULT 0,
                    channels INTEGER DEFAULT 2,
                    codec TEXT DEFAULT '',
                    filesize INTEGER DEFAULT 0,
                    play_count INTEGER DEFAULT 0,
                    last_played REAL,
                    favorite INTEGER DEFAULT 0,
                    has_art INTEGER DEFAULT 0,
                    folder TEXT DEFAULT '',
                    added REAL DEFAULT 0
                );
                CREATE TABLE history (track_id INTEGER, ts REAL);
                INSERT INTO tracks (id, path, title, play_count) VALUES (1, 'a.flac', 'Alpha', 2);
                INSERT INTO tracks (id, path, title, play_count) VALUES (2, 'b.flac', 'Beta', 1);
                INSERT INTO history (track_id, ts) VALUES (1, 100.0);
                INSERT INTO history (track_id, ts) VALUES (2, 200.0);",
            )?;
        }

        let db = Database::open_at(&db_path)?;
        let initial = db.get_smart_recently_played(10)?;
        assert_eq!(initial.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2, 1]);

        db.increment_play_count(1)?;
        let after = db.get_smart_recently_played(10)?;
        assert_eq!(after.iter().map(|t| t.id).collect::<Vec<_>>(), vec![1, 2]);
        Ok(())
    }

    #[test]
    fn test_playlist_cover_path_migration_crud_and_storage() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let db_path = dir.path().join("legacy_pl.db");
        {
            let raw = Connection::open(&db_path)?;
            raw.execute_batch(
                "CREATE TABLE playlists (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    created REAL DEFAULT 0.0,
                    description TEXT DEFAULT ''
                );
                INSERT INTO playlists (id, name, created, description) VALUES (7, 'Legacy Mix', 100.0, '');",
            )?;
        }

        let db = Database::open_at(&db_path)?;
        let pls = db.get_playlists()?;
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].name, "Legacy Mix");
        assert!(pls[0].cover_path.is_none());

        // Save custom cover copy into isolated TempDir
        let covers_dir = dir.path().join("playlist_covers");
        let src_img = dir.path().join("source.png");
        let mut img = image::RgbaImage::new(16, 16);
        for p in img.pixels_mut() {
            *p = image::Rgba([140, 90, 240, 255]);
        }
        img.save(&src_img)?;

        let saved_cover = save_playlist_cover_to_dir(&covers_dir, 7, &src_img)?;
        assert!(saved_cover.is_file());
        let saved_str = saved_cover.to_string_lossy().to_string();
        db.update_playlist(7, "Renamed Mix", Some(&saved_str))?;

        let updated = db.get_playlists()?;
        assert_eq!(updated[0].name, "Renamed Mix");
        assert_eq!(updated[0].cover_path.as_deref(), Some(saved_str.as_str()));

        // Replacing with JPG cleans up old .png cover
        let src_jpg = dir.path().join("source2.jpg");
        image::DynamicImage::ImageRgba8(img).to_rgb8().save(&src_jpg)?;
        let saved_jpg = save_playlist_cover_to_dir(&covers_dir, 7, &src_jpg)?;
        assert!(saved_jpg.is_file());
        assert!(!saved_cover.exists(), "old png extension file should be removed");

        // Corrupt replacement must fail while keeping the existing valid .jpg cover untouched
        let corrupt = dir.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not a valid image")?;
        assert!(save_playlist_cover_to_dir(&covers_dir, 7, &corrupt).is_err());
        assert!(saved_jpg.is_file(), "existing cover must survive failed replacement");

        delete_playlist_cover_files(&covers_dir, 7);
        assert!(!saved_jpg.exists());
        Ok(())
    }

    #[test]
    fn test_track_trim_migration_rescan_preservation_and_validation() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let db_path = dir.path().join("legacy_trim.db");
        {
            let raw = Connection::open(&db_path)?;
            raw.execute_batch(
                "CREATE TABLE tracks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    path TEXT UNIQUE NOT NULL,
                    title TEXT DEFAULT '',
                    artist TEXT DEFAULT '',
                    albumartist TEXT DEFAULT '',
                    album TEXT DEFAULT '',
                    genre TEXT DEFAULT '',
                    year INTEGER DEFAULT 0,
                    track INTEGER DEFAULT 0,
                    duration REAL DEFAULT 0.0,
                    bitrate INTEGER DEFAULT 0,
                    samplerate INTEGER DEFAULT 0,
                    channels INTEGER DEFAULT 2,
                    codec TEXT DEFAULT '',
                    filesize INTEGER DEFAULT 0,
                    play_count INTEGER DEFAULT 0,
                    favorite INTEGER DEFAULT 0,
                    has_art INTEGER DEFAULT 0,
                    folder TEXT DEFAULT '',
                    added REAL DEFAULT 0
                );
                INSERT INTO tracks (id, path, title, duration) VALUES (1, 'song.flac', 'Track One', 200.0);",
            )?;
        }

        let db = Database::open_at(&db_path)?;
        let initial = db.get_track_by_id(1)?.expect("migrated track");
        assert_eq!(initial.trim_start_ms, None);
        assert_eq!(initial.trim_end_ms, None);

        // Save valid trim bounds
        db.update_track_trim(1, Some(12_500), Some(180_000))?;
        let trimmed = db.get_track_by_id(1)?.expect("trimmed track");
        assert_eq!(trimmed.trim_start_ms, Some(12_500));
        assert_eq!(trimmed.trim_end_ms, Some(180_000));

        // Simulate library rescan via upsert_tracks_batch + upsert_track -> trims must persist!
        let mut rescanned = dummy_track("song.flac", "Track One Updated", "Artist", 200.0);
        rescanned.trim_start_ms = None;
        rescanned.trim_end_ms = None;
        db.upsert_tracks_batch(&[rescanned.clone()])?;
        db.upsert_track(&rescanned)?;

        let after_rescan = db.get_track_by_path("song.flac")?.expect("rescanned track");
        assert_eq!(after_rescan.title, "Track One Updated");
        assert_eq!(after_rescan.trim_start_ms, Some(12_500));
        assert_eq!(after_rescan.trim_end_ms, Some(180_000));

        // Validation rules
        assert!(validate_trim_bounds(Some(50_000), Some(40_000), 200_000).is_err());
        assert!(validate_trim_bounds(Some(50_000), Some(50_500), 200_000).is_err());
        assert_eq!(
            validate_trim_bounds(Some(0), Some(200_000), 200_000),
            Ok((None, None))
        );
        assert_eq!(
            validate_trim_bounds(Some(10_000), Some(190_000), 200_000),
            Ok((Some(10_000), Some(190_000)))
        );
        Ok(())
    }

    #[test]
    fn test_download_jobs_migration_recovery_and_cancel_isolation() -> Result<()> {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = Database::open_at(&dir.path().join("library.db"))?;

        let make_rec = |id: &str, status: &str, created: i64, err: Option<&str>| DownloadJobRecord {
            id: id.to_string(),
            title: format!("Title {id}"),
            artist: "Artist".to_string(),
            album: Some("Album".to_string()),
            duration_secs: Some(210),
            source_url: None,
            provider_key: Some(format!("deezer:{id}")),
            cover_url: Some("https://cdn.example/c.jpg".to_string()),
            format: "M4A".to_string(),
            status: status.to_string(),
            output_path: None,
            error_msg: err.map(str::to_string),
            created_at: created,
            updated_at: created,
        };

        db.upsert_download_job(&make_rec("dl_active", "downloading", 10, None))?;
        db.upsert_download_job(&make_rec("dl_queued", "queued", 20, None))?;
        db.upsert_download_job(&make_rec("dl_done", "completed", 30, None))?;
        db.upsert_download_job(&make_rec("dl_fail", "failed", 40, Some("network timeout")))?;
        db.upsert_download_job(&make_rec("dl_cancel", "canceled", 50, Some("Download cancelled")))?;

        let (queued, history) = db.recover_interrupted_download_jobs()?;
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].id, "dl_active");
        assert_eq!(queued[0].status, "queued");
        assert_eq!(queued[1].id, "dl_queued");

        // Canceled jobs must NEVER resurrect into queued OR history
        assert!(!queued.iter().any(|r| r.id == "dl_cancel"));
        assert!(!history.iter().any(|r| r.id == "dl_cancel"));
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].id, "dl_fail");
        assert_eq!(history[1].id, "dl_done");

        // Clear finished keeps queued jobs intact
        db.clear_finished_download_jobs()?;
        let (queued_after, history_after) = db.recover_interrupted_download_jobs()?;
        assert_eq!(queued_after.len(), 2);
        assert!(history_after.is_empty());
        Ok(())
    }

    #[test]
    fn test_recent_searches_dedup_ordering_remove_and_clear() -> Result<()> {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = Database::open_at(&dir.path().join("library.db"))?;

        db.upsert_recent_search("artist", "yorushika", "Yorushika", "Artist", None, "local")?;
        db.upsert_recent_search("song", "trk:1", "Haru", "Song · Yorushika", Some("C:\\music\\haru.flac"), "local")?;
        db.upsert_recent_search("album", "alb:1", "Magic", "Album · Ado", None, "deezer")?;

        // Re-selecting Yorushika must bump it to the top without creating a duplicate
        db.upsert_recent_search("artist", "yorushika", "Yorushika", "Artist", None, "local")?;

        let list = db.list_recent_searches(12)?;
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].title, "Yorushika");
        assert_eq!(list[1].title, "Magic");
        assert_eq!(list[2].title, "Haru");

        // Single-item removal
        db.remove_recent_search(list[1].id)?;
        let after_rm = db.list_recent_searches(12)?;
        assert_eq!(after_rm.len(), 2);
        assert!(!after_rm.iter().any(|r| r.title == "Magic"));

        // Clear all
        db.clear_recent_searches()?;
        assert!(db.list_recent_searches(12)?.is_empty());
        Ok(())
    }

    #[test]
    fn test_plugin_settings_persistence_roundtrip() -> Result<()> {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = Database::open_at(&dir.path().join("library.db"))?;

        assert_eq!(db.get_plugin_setting("com.test.lastfm", "api_key")?, None);
        db.set_plugin_settings(
            "com.test.lastfm",
            &[
                ("api_key".to_string(), "k123".to_string()),
                ("enabled_flag".to_string(), "true".to_string()),
            ],
        )?;
        assert_eq!(
            db.get_plugin_setting("com.test.lastfm", "api_key")?,
            Some("k123".to_string())
        );

        // Overwrite existing key via UPSERT
        db.set_plugin_settings(
            "com.test.lastfm",
            &[("api_key".to_string(), "k456".to_string())],
        )?;
        let map = db.get_plugin_settings("com.test.lastfm")?;
        assert_eq!(map.get("api_key").map(String::as_str), Some("k456"));
        assert_eq!(map.get("enabled_flag").map(String::as_str), Some("true"));
        Ok(())
    }

    #[test]
    fn test_stream_version_overrides_roundtrip() -> Result<()> {
        let db = Database::open_in_memory()?;
        let key = "deezer:123456";

        assert_eq!(db.get_stream_version_override(key)?, None);

        db.upsert_stream_version_override(
            key,
            "vid_studio_1",
            "Midnight City",
            "M83 - Topic",
            Some(243),
        )?;

        let loaded = db
            .get_stream_version_override(key)?
            .expect("override should exist");
        assert_eq!(loaded.track_key, key);
        assert_eq!(loaded.source_id, "vid_studio_1");
        assert_eq!(loaded.title, "Midnight City");
        assert_eq!(loaded.channel, "M83 - Topic");
        assert_eq!(loaded.duration_sec, Some(243));
        assert!(loaded.updated_at > 0);

        // Overwrite existing override via upsert
        db.upsert_stream_version_override(
            key,
            "vid_acoustic_2",
            "Midnight City (Acoustic)",
            "M83",
            None,
        )?;
        let updated = db
            .get_stream_version_override(key)?
            .expect("updated override should exist");
        assert_eq!(updated.source_id, "vid_acoustic_2");
        assert_eq!(updated.duration_sec, None);

        // Delete override (Reset to Auto)
        db.delete_stream_version_override(key)?;
        assert_eq!(db.get_stream_version_override(key)?, None);
        Ok(())
    }
}
