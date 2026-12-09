use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: u32,
    pub track_number: u32,
    pub duration_secs: f64,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: String,
    pub file_size: u64,
    pub play_count: u32,
    pub favorite: bool,
    pub has_art: bool,
    pub folder: String,
    #[serde(default)]
    pub added_at: f64,
    #[serde(default)]
    pub trim_start_ms: Option<u64>,
    #[serde(default)]
    pub trim_end_ms: Option<u64>,
}

impl Track {
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            if let Some(name) = std::path::Path::new(&self.path).file_stem() {
                return name.to_str().unwrap_or("Unknown Title");
            }
            "Unknown Title"
        } else {
            &self.title
        }
    }

    pub fn display_artist(&self) -> &str {
        if !self.artist.trim().is_empty() {
            &self.artist
        } else if !self.album_artist.trim().is_empty() {
            &self.album_artist
        } else {
            "Unknown Artist"
        }
    }

    pub fn display_album(&self) -> &str {
        if self.album.trim().is_empty() {
            "Unknown Album"
        } else {
            &self.album
        }
    }

    pub fn formatted_duration(&self) -> String {
        format_time_secs(self.duration_secs)
    }

    pub fn effective_duration_ms(&self) -> u64 {
        (self.duration_secs.max(0.0) * 1000.0).round() as u64
    }

    pub fn is_lossless(&self) -> bool {
        let f = self.format.to_uppercase();
        f == "FLAC" || f == "WAV" || f == "ALAC" || f == "AIFF"
    }

    pub fn is_hires(&self) -> bool {
        self.is_lossless() && (self.sample_rate >= 88200 || self.bitrate_kbps > 1500)
    }

    pub fn bit_depth_sample_rate_str(&self) -> String {
        if self.sample_rate == 0 {
            if self.format.trim().is_empty() {
                "AUDIO".to_string()
            } else {
                self.format.trim().to_uppercase()
            }
        } else if !self.is_lossless() {
            if self.bitrate_kbps > 0 {
                format!("{} kbps", self.bitrate_kbps)
            } else if self.format.trim().is_empty() {
                "AUDIO".to_string()
            } else {
                self.format.trim().to_uppercase()
            }
        } else {
            let khz_str = if self.sample_rate.is_multiple_of(1000) {
                format!("{} kHz", self.sample_rate / 1000)
            } else if self.sample_rate.is_multiple_of(100) {
                format!("{:.1} kHz", self.sample_rate as f64 / 1000.0)
            } else {
                format!("{:.2} kHz", self.sample_rate as f64 / 1000.0)
            };
            let bits = if self.is_hires() { 24 } else { 16 };
            format!("{}-bit / {}", bits, khz_str)
        }
    }

    /// Compact single-pill badge shared across player bar and compact surfaces: `(label, is_hires)`.
    pub fn compact_quality_badge(&self) -> (String, bool) {
        let fmt = if self.format.trim().is_empty() {
            "AUDIO".to_string()
        } else {
            self.format.trim().to_uppercase()
        };
        if self.is_lossless() {
            let is_hires = self.is_hires();
            if self.sample_rate > 0 {
                let khz = if self.sample_rate.is_multiple_of(1000) {
                    format!("{}", self.sample_rate / 1000)
                } else {
                    format!("{:.1}", self.sample_rate as f64 / 1000.0)
                };
                let bits = if is_hires { 24 } else { 16 };
                (format!("{fmt} {bits}/{khz}"), is_hires)
            } else {
                (fmt, false)
            }
        } else if self.bitrate_kbps > 0 {
            (format!("{fmt} {}k", self.bitrate_kbps), false)
        } else {
            (fmt, false)
        }
    }

    pub fn quality_badge_text(&self) -> &str {
        if self.is_hires() {
            "HI-RES"
        } else if self.format.eq_ignore_ascii_case("FLAC") {
            "FLAC"
        } else if self.is_lossless() {
            "LOSSLESS"
        } else {
            "AUDIO"
        }
    }

    pub fn tech_summary_str(&self) -> String {
        let fmt = if self.format.trim().is_empty() {
            "AUDIO"
        } else {
            self.format.trim()
        };
        let fmt_upper = fmt.to_uppercase();
        let sr = self.bit_depth_sample_rate_str();
        let dur = self.formatted_duration();
        format!("{} · {} · {} · played {}x", fmt_upper, sr, dur, self.play_count)
    }

    pub fn relative_added_str(&self) -> String {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        format_relative_added(self.added_at, now_secs)
    }

    /// Whether this track represents an external audio stream rather than a local file.
    pub fn is_stream(&self) -> bool {
        self.format.eq_ignore_ascii_case("STREAM")
            || self.path.starts_with("stream:")
            || self.path.starts_with("spotify:")
            || self.path.starts_with("deezer:")
            || self.path.starts_with("youtube:")
            || self.path.starts_with("http://")
            || self.path.starts_with("https://")
    }

    /// Convert a streaming track into a `StreamTrack` representation.
    /// Returns `None` if this track is a local audio file.
    pub fn to_stream_track(&self) -> Option<crate::streams::StreamTrack> {
        if !self.is_stream() {
            return None;
        }

        let (provider, id) = if self.path.starts_with("stream:") {
            let parts: Vec<&str> = self.path.split(':').collect();
            let prov = parts.get(1).copied().unwrap_or("spotify");
            let track_id = parts.get(2).copied().unwrap_or(&self.path);
            (prov.to_string(), track_id.to_string())
        } else if self.path.starts_with("deezer:") {
            ("deezer".to_string(), self.path.clone())
        } else if self.path.starts_with("spotify:") {
            let parts: Vec<&str> = self.path.split(':').collect();
            let track_id = parts.last().copied().unwrap_or(&self.path);
            ("spotify".to_string(), track_id.to_string())
        } else if self.path.starts_with("youtube:") {
            let parts: Vec<&str> = self.path.split(':').collect();
            let track_id = parts.last().copied().unwrap_or(&self.path);
            ("youtube".to_string(), track_id.to_string())
        } else if self.path.contains("youtube.com") || self.path.contains("youtu.be") {
            ("youtube".to_string(), self.path.clone())
        } else {
            (
                "spotify".to_string(),
                if self.id > 0 {
                    self.id.to_string()
                } else {
                    self.path.clone()
                },
            )
        };

        let uri = if !self.path.trim().is_empty() {
            self.path.clone()
        } else {
            format!("spotify:track:{id}")
        };

        Some(crate::streams::StreamTrack {
            id,
            title: self.display_title().to_string(),
            artist: self.display_artist().to_string(),
            album: self.display_album().to_string(),
            duration_secs: self.duration_secs,
            art_url: None,
            uri,
            provider,
            local_track_id: None,
            local_path: None,
        })
    }
}

pub fn format_relative_added(added_at: f64, now_secs: f64) -> String {
    if added_at <= 0.0 {
        return "—".to_string();
    }
    let elapsed = (now_secs - added_at).max(0.0);
    let days = (elapsed / 86_400.0).floor() as u64;
    match days {
        0 => "today".to_string(),
        1 => "yesterday".to_string(),
        2..=6 => format!("{days} d"),
        7..=29 => format!("{} w", days / 7),
        30..=364 => format!("{} mo", days / 30),
        _ => format!("{} y", days / 365),
    }
}

pub fn format_time_secs(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let mins = total / 60;
    let remaining = total % 60;
    format!("{:02}:{:02}", mins, remaining)
}

/// Formats milliseconds as `mm:ss.t` (one tenth of a second) for trim and A-B loop inputs.
pub fn format_timecode_ms(ms: u64) -> String {
    let total_tenths = (ms + 50) / 100;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{:02}:{:02}.{:1}", mins, secs, tenths)
}

/// Parses `""` as `Ok(None)`, or `ss[.frac]`, `mm:ss[.frac]`, `hh:mm:ss[.frac]` into milliseconds.
pub fn parse_timecode_ms(raw: &str) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    let (hours, mins, secs_str): (u64, u64, &str) = match parts.as_slice() {
        [s] => (0, 0, s),
        [m, s] => {
            let m_val: u64 = m
                .trim()
                .parse()
                .map_err(|_| format!("Invalid minutes in '{trimmed}'"))?;
            (0, m_val, s)
        }
        [h, m, s] => {
            let h_val: u64 = h
                .trim()
                .parse()
                .map_err(|_| format!("Invalid hours in '{trimmed}'"))?;
            let m_val: u64 = m
                .trim()
                .parse()
                .map_err(|_| format!("Invalid minutes in '{trimmed}'"))?;
            if m_val >= 60 {
                return Err(format!("Minutes must be < 60 in '{trimmed}'"));
            }
            (h_val, m_val, s)
        }
        _ => return Err(format!("Expected ss.s or mm:ss.s format, got '{trimmed}'")),
    };

    let secs_f: f64 = secs_str
        .trim()
        .parse()
        .map_err(|_| format!("Invalid seconds in '{trimmed}'"))?;
    if !secs_f.is_finite() || secs_f < 0.0 || (parts.len() > 1 && secs_f >= 60.0) {
        return Err(format!("Seconds out of range in '{trimmed}'"));
    }

    let total_ms = ((hours * 3600 + mins * 60) * 1000)
        .saturating_add((secs_f * 1000.0).round() as u64);
    Ok(Some(total_ms))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub created: f64,
    pub description: String,
    pub track_count: usize,
    #[serde(default)]
    pub cover_path: Option<String>,
}

impl Playlist {
    pub fn formatted_total_duration(tracks: &[Track]) -> String {
        let total_secs: f64 = tracks.iter().map(|t| t.duration_secs.max(0.0)).sum();
        let total_mins = (total_secs.round() as u64) / 60;
        let hours = total_mins / 60;
        let mins = total_mins % 60;

        if hours > 0 {
            if mins > 0 {
                format!("{} h {} min", hours, mins)
            } else {
                format!("{} h", hours)
            }
        } else {
            format!("{} min", mins)
        }
    }

    pub fn total_duration_formatted(&self, tracks: &[Track]) -> String {
        Self::formatted_total_duration(tracks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track() -> Track {
        Track {
            id: 1,
            path: "C:/music/test.flac".to_string(),
            title: "Midnight Echoes".to_string(),
            artist: "Solaris".to_string(),
            album: "Celestial".to_string(),
            album_artist: "Solaris".to_string(),
            genre: "Ambient".to_string(),
            year: 2024,
            track_number: 1,
            duration_secs: 239.0,
            bitrate_kbps: 920,
            sample_rate: 44100,
            channels: 2,
            format: "FLAC".to_string(),
            file_size: 25_000_000,
            play_count: 1,
            favorite: false,
            has_art: false,
            folder: "C:/music".to_string(),
            added_at: 0.0,
            trim_start_ms: None,
            trim_end_ms: None,
        }
    }

    #[test]
    fn test_bit_depth_sample_rate_str_variations() {
        let mut track = sample_track();

        // 44.1 kHz standard 16-bit
        track.sample_rate = 44100;
        track.bitrate_kbps = 800;
        assert_eq!(track.bit_depth_sample_rate_str(), "16-bit / 44.1 kHz");

        // 48 kHz standard 16-bit
        track.sample_rate = 48000;
        track.bitrate_kbps = 800;
        assert_eq!(track.bit_depth_sample_rate_str(), "16-bit / 48 kHz");

        // 48 kHz hi-res via high bitrate
        track.bitrate_kbps = 1600;
        assert_eq!(track.bit_depth_sample_rate_str(), "24-bit / 48 kHz");

        // 88.2 kHz hi-res
        track.sample_rate = 88200;
        track.bitrate_kbps = 1200;
        assert_eq!(track.bit_depth_sample_rate_str(), "24-bit / 88.2 kHz");

        // 96 kHz hi-res
        track.sample_rate = 96000;
        track.bitrate_kbps = 1200;
        assert_eq!(track.bit_depth_sample_rate_str(), "24-bit / 96 kHz");

        // 192 kHz hi-res
        track.sample_rate = 192000;
        track.bitrate_kbps = 1200;
        assert_eq!(track.bit_depth_sample_rate_str(), "24-bit / 192 kHz");

        // Zero sample rate fallback to format
        track.sample_rate = 0;
        track.format = "flac".to_string();
        assert_eq!(track.bit_depth_sample_rate_str(), "FLAC");

        track.format = "".to_string();
        assert_eq!(track.bit_depth_sample_rate_str(), "AUDIO");
    }

    #[test]
    fn test_quality_badge_text() {
        let mut track = sample_track();

        // Hi-res (high sample rate)
        track.sample_rate = 96000;
        track.format = "FLAC".to_string();
        assert_eq!(track.quality_badge_text(), "HI-RES");

        // Hi-res (high bitrate)
        track.sample_rate = 44100;
        track.bitrate_kbps = 1600;
        assert_eq!(track.quality_badge_text(), "HI-RES");

        // FLAC lossless (standard)
        track.sample_rate = 44100;
        track.bitrate_kbps = 800;
        track.format = "FLAC".to_string();
        assert_eq!(track.quality_badge_text(), "FLAC");

        track.format = "flac".to_string();
        assert_eq!(track.quality_badge_text(), "FLAC");

        // Non-FLAC lossless
        track.format = "WAV".to_string();
        assert_eq!(track.quality_badge_text(), "LOSSLESS");

        track.format = "ALAC".to_string();
        assert_eq!(track.quality_badge_text(), "LOSSLESS");

        // Lossy
        track.format = "MP3".to_string();
        assert_eq!(track.quality_badge_text(), "AUDIO");

        track.format = "AAC".to_string();
        assert_eq!(track.quality_badge_text(), "AUDIO");
    }

    #[test]
    fn test_compact_quality_badge_matches_real_metadata() {
        let mut track = sample_track();
        track.format = "FLAC".to_string();
        track.sample_rate = 48000;
        track.bitrate_kbps = 1800;
        assert!(track.is_hires());
        assert_eq!(track.compact_quality_badge(), ("FLAC 24/48".to_string(), true));

        track.sample_rate = 44100;
        track.bitrate_kbps = 900;
        assert!(!track.is_hires());
        assert_eq!(track.compact_quality_badge(), ("FLAC 16/44.1".to_string(), false));

        track.sample_rate = 0;
        assert_eq!(track.compact_quality_badge(), ("FLAC".to_string(), false));

        track.format = "MP3".to_string();
        track.sample_rate = 48000;
        track.bitrate_kbps = 1600;
        assert!(!track.is_hires());
        assert_eq!(track.bit_depth_sample_rate_str(), "1600 kbps");
        assert_eq!(track.compact_quality_badge(), ("MP3 1600k".to_string(), false));
    }

    #[test]
    fn test_tech_summary_str() {
        let mut track = sample_track();
        track.format = "FLAC".to_string();
        track.sample_rate = 48000;
        track.bitrate_kbps = 1600; // hires 24-bit
        track.duration_secs = 239.0;
        track.play_count = 1;

        assert_eq!(
            track.tech_summary_str(),
            "FLAC · 24-bit / 48 kHz · 03:59 · played 1x"
        );
    }

    #[test]
    fn test_relative_added_str() {
        let now = 1_750_000_000.0;
        assert_eq!(format_relative_added(0.0, now), "—");
        assert_eq!(format_relative_added(-10.0, now), "—");
        assert_eq!(format_relative_added(now + 60.0, now), "today");
        assert_eq!(format_relative_added(now - 3600.0, now), "today");
        assert_eq!(format_relative_added(now - 86_400.0, now), "yesterday");
        assert_eq!(format_relative_added(now - 3.0 * 86_400.0, now), "3 d");
        assert_eq!(format_relative_added(now - 14.0 * 86_400.0, now), "2 w");
        assert_eq!(format_relative_added(now - 45.0 * 86_400.0, now), "1 mo");
        assert_eq!(format_relative_added(now - 400.0 * 86_400.0, now), "1 y");

        let current_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let mut track = sample_track();
        track.added_at = 0.0;
        assert_eq!(track.relative_added_str(), "—");
        track.added_at = current_now - 30.0;
        assert_eq!(track.relative_added_str(), "today");
    }

    #[test]
    fn test_playlist_formatted_total_duration() {
        // Empty tracks
        assert_eq!(Playlist::formatted_total_duration(&[]), "0 min");

        // 42 minutes: 42 * 60 = 2520 secs
        let mut t1 = sample_track();
        t1.duration_secs = 2520.0;
        assert_eq!(Playlist::formatted_total_duration(&[t1.clone()]), "42 min");

        // 1 h 34 min: (60 + 34) * 60 = 5640 secs
        let mut t2 = sample_track();
        t2.duration_secs = 3120.0; // t1 (2520) + t2 (3120) = 5640 (94 mins = 1h 34min)
        assert_eq!(
            Playlist::formatted_total_duration(&[t1.clone(), t2]),
            "1 h 34 min"
        );

        // Exactly 1 hour: 3600 secs
        let mut t3 = sample_track();
        t3.duration_secs = 3600.0;
        assert_eq!(Playlist::formatted_total_duration(&[t3]), "1 h");
    }

    #[test]
    fn test_track_is_stream_and_to_stream_track() {
        let mut local = sample_track();
        local.path = "C:/Music/test.flac".to_string();
        local.format = "FLAC".to_string();
        assert!(!local.is_stream());
        assert_eq!(local.to_stream_track(), None);

        let mut stream_track = sample_track();
        stream_track.path = "spotify:track:4cOdK2wGLETKBW3PvgPWqT".to_string();
        stream_track.format = "STREAM".to_string();
        assert!(stream_track.is_stream());
        let st = stream_track.to_stream_track().expect("stream track");
        assert_eq!(st.provider, "spotify");
        assert_eq!(st.id, "4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(st.uri, "spotify:track:4cOdK2wGLETKBW3PvgPWqT");

        let mut yt_track = sample_track();
        yt_track.path = "stream:youtube:dQw4w9WgXcQ".to_string();
        yt_track.format = "STREAM".to_string();
        assert!(yt_track.is_stream());
        let yt_st = yt_track.to_stream_track().expect("yt stream track");
        assert_eq!(yt_st.provider, "youtube");
        assert_eq!(yt_st.id, "dQw4w9WgXcQ");

        let mut dz_track = sample_track();
        dz_track.path = "deezer:3135553".to_string();
        dz_track.format = "STREAM".to_string();
        assert!(dz_track.is_stream());
        let dz_st = dz_track.to_stream_track().expect("deezer stream track");
        assert_eq!(dz_st.provider, "deezer");
        assert_eq!(dz_st.id, "deezer:3135553");
        assert_eq!(dz_st.uri, "deezer:3135553");
    }

    #[test]
    fn test_timecode_ms_parse_and_format_roundtrip() {
        assert_eq!(parse_timecode_ms(""), Ok(None));
        assert_eq!(parse_timecode_ms("   "), Ok(None));
        assert_eq!(parse_timecode_ms("01:23.4"), Ok(Some(83_400)));
        assert_eq!(parse_timecode_ms("0:05"), Ok(Some(5_000)));
        assert_eq!(parse_timecode_ms("12.5"), Ok(Some(12_500)));
        assert_eq!(parse_timecode_ms("1:02:03.2"), Ok(Some(3_723_200)));
        assert!(parse_timecode_ms("abc").is_err());
        assert!(parse_timecode_ms("01:75").is_err());

        assert_eq!(format_timecode_ms(0), "00:00.0");
        assert_eq!(format_timecode_ms(83_400), "01:23.4");
        assert_eq!(parse_timecode_ms(&format_timecode_ms(145_700)), Ok(Some(145_700)));
    }
}


