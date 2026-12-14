use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::ogg::OggPictureStorage;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct EditableTrackTags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_bytes: Option<Vec<u8>>,
    pub cover_dims: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverEdit {
    Keep,
    Replace { bytes: Vec<u8>, mime: String },
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackTagEdit {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: CoverEdit,
}

fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::load_from_memory(bytes)
        .ok()
        .map(|img| (img.width(), img.height()))
}

fn mime_from_str(mime: &str) -> MimeType {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => MimeType::Jpeg,
        _ => MimeType::Png,
    }
}

/// Read current editable metadata (title, artist, album, embedded front cover) from a local audio file.
pub fn read_editable_tags(path: &Path) -> Result<EditableTrackTags, String> {
    if !path.is_file() {
        return Err(format!("File does not exist: {}", path.display()));
    }
    let tagged_file = Probe::open(path)
        .map_err(|e| format!("Failed to open audio file: {e}"))?
        .read()
        .map_err(|e| format!("Failed to read audio tags: {e}"))?;

    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    if let Some(tag) = tagged_file.primary_tag().or_else(|| tagged_file.first_tag()) {
        if let Some(t) = tag.title() {
            title = t.to_string();
        }
        if let Some(a) = tag.artist() {
            artist = a.to_string();
        }
        if let Some(al) = tag.album() {
            album = al.to_string();
        }
    }

    let mut cover_bytes = tagged_file
        .tags()
        .iter()
        .flat_map(|t| t.pictures().iter())
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| {
            tagged_file
                .tags()
                .iter()
                .flat_map(|t| t.pictures().iter())
                .next()
        })
        .map(|p| p.data().to_vec());

    // Fallback for native FLAC picture blocks not exposed through primary_tag
    if cover_bytes.is_none()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
    {
        if let Ok(mut f) = fs::File::open(path) {
            if let Ok(flac_file) = FlacFile::read_from(&mut f, lofty::config::ParseOptions::new()) {
                cover_bytes = flac_file
                    .pictures()
                    .iter()
                    .find(|(p, _)| p.pic_type() == PictureType::CoverFront)
                    .or_else(|| flac_file.pictures().first())
                    .map(|(p, _)| p.data().to_vec());
            }
        }
    }

    let cover_dims = cover_bytes.as_deref().and_then(image_dimensions);
    Ok(EditableTrackTags {
        title,
        artist,
        album,
        cover_bytes,
        cover_dims,
    })
}

#[derive(Debug, Clone)]
pub struct LoadedCoverImage {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub dims: (u32, u32),
}

/// Validate and normalize an image file (PNG/JPG/WebP) into bytes suitable for embedding or preview.
pub fn load_cover_image_file(path: &Path) -> Result<LoadedCoverImage, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read image: {e}"))?;
    let dyn_img =
        image::load_from_memory(&raw).map_err(|e| format!("Unsupported or corrupt image: {e}"))?;
    let max_dim = 1600_u32;
    let needs_resize = dyn_img.width() > max_dim || dyn_img.height() > max_dim;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if !needs_resize && (ext == "jpg" || ext == "jpeg" || ext == "png") {
        let mime = if ext == "png" {
            "image/png".to_string()
        } else {
            "image/jpeg".to_string()
        };
        let dims = (dyn_img.width(), dyn_img.height());
        return Ok(LoadedCoverImage {
            bytes: raw,
            mime,
            dims,
        });
    }

    let out_img = if needs_resize {
        dyn_img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    };
    let dims = (out_img.width(), out_img.height());
    let mut buf = std::io::Cursor::new(Vec::new());
    if ext == "jpg" || ext == "jpeg" {
        let rgb = out_img.to_rgb8();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
        enc.encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("Failed to encode cover JPEG: {e}"))?;
        Ok(LoadedCoverImage {
            bytes: buf.into_inner(),
            mime: "image/jpeg".to_string(),
            dims,
        })
    } else {
        out_img
            .write_to(&mut buf, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to encode cover PNG: {e}"))?;
        Ok(LoadedCoverImage {
            bytes: buf.into_inner(),
            mime: "image/png".to_string(),
            dims,
        })
    }
}

/// Write title, artist, and optional front cover edits to an audio file via `lofty`.
pub fn write_track_tags(path: &Path, edit: &TrackTagEdit) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("File does not exist: {}", path.display()));
    }

    let mut tagged_file = Probe::open(path)
        .map_err(|e| format!("Failed to open file for tagging: {e}"))?
        .read()
        .map_err(|e| format!("Failed to read file tags: {e}"))?;

    let is_flac = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"));

    // For Replace/Remove, clear CoverFront from every existing tag so duplicate covers never linger.
    if !matches!(edit.cover, CoverEdit::Keep) {
        let tag_types: Vec<_> = tagged_file.tags().iter().map(|t| t.tag_type()).collect();
        for tt in tag_types {
            if let Some(t) = tagged_file.tag_mut(tt) {
                t.remove_picture_type(PictureType::CoverFront);
            }
        }
    }

    if tagged_file.primary_tag().is_none() && tagged_file.first_tag().is_none() {
        let tag_type = tagged_file.primary_tag_type();
        tagged_file.insert_tag(Tag::new(tag_type));
    }

    {
        let tag = if tagged_file.primary_tag().is_some() {
            tagged_file.primary_tag_mut()
        } else {
            tagged_file.first_tag_mut()
        }
        .ok_or_else(|| "Failed to locate writable tag container".to_string())?;

        tag.set_title(edit.title.trim().to_string());
        tag.set_artist(edit.artist.trim().to_string());
        let trimmed_album = edit.album.trim();
        if trimmed_album.is_empty() {
            tag.remove_key(&ItemKey::AlbumTitle);
        } else {
            tag.set_album(trimmed_album.to_string());
        }

        match &edit.cover {
            CoverEdit::Keep => {}
            CoverEdit::Remove => {
                tag.remove_picture_type(PictureType::CoverFront);
            }
            CoverEdit::Replace { bytes, mime } => {
                tag.remove_picture_type(PictureType::CoverFront);
                let pic = Picture::new_unchecked(
                    PictureType::CoverFront,
                    Some(mime_from_str(mime)),
                    None,
                    bytes.clone(),
                );
                tag.push_picture(pic);
            }
        }
    }

    tagged_file
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| format!("Failed to save tags (is file read-only or locked?): {e}"))?;

    // Sync native FLAC picture blocks if caller removed or replaced CoverFront.
    if is_flac && !matches!(edit.cover, CoverEdit::Keep) {
        let mut f = fs::OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|e| format!("Failed to open FLAC for picture sync: {e}"))?;
        let mut flac_file = FlacFile::read_from(&mut f, lofty::config::ParseOptions::new())
            .map_err(|e| format!("Failed to read FLAC picture blocks: {e}"))?;
        drop(f);
        flac_file.remove_picture_type(PictureType::CoverFront);
        if let CoverEdit::Replace { bytes, mime } = &edit.cover {
            let pic = Picture::new_unchecked(
                PictureType::CoverFront,
                Some(mime_from_str(mime)),
                None,
                bytes.clone(),
            );
            flac_file
                .insert_picture(pic, None)
                .map_err(|e| format!("Failed to insert FLAC cover picture: {e}"))?;
        }
        flac_file
            .save_to_path(path, WriteOptions::default())
            .map_err(|e| format!("Failed to save FLAC picture block: {e}"))?;
    }

    Ok(())
}

/// Write `album` and replace the embedded cover in the file, then sync the `tracks` row.
/// Title and artist are kept as they are in the file.
pub fn apply_album_and_cover(
    db: &crate::library::db::Database,
    track_id: i64,
    path: &Path,
    album: &str,
    cover: Vec<u8>,
) -> Result<(), String> {
    let cur = read_editable_tags(path)?;
    let mime = if cover.starts_with(&[0x89, 0x50, 0x4E, 0x47]) { "image/png" } else { "image/jpeg" };
    write_track_tags(
        path,
        &TrackTagEdit {
            title: cur.title.clone(),
            artist: cur.artist.clone(),
            album: album.to_string(),
            cover: CoverEdit::Replace { bytes: cover, mime: mime.to_string() },
        },
    )?;
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    db.update_track_metadata(track_id, &cur.title, &cur.artist, album, true, meta.len(), mtime)
        .map_err(|e| format!("Tags saved to file, but DB update failed: {e}"))
}

/// Applies non-empty metadata fields and optional cover art returned by a metadata plugin.
/// Existing file/DB fields are preserved whenever a patch field is `None` or blank.
pub fn apply_plugin_metadata_patch(
    db: &crate::library::db::Database,
    track: &crate::library::model::Track,
    patch: &crate::plugins::PluginMetadataPatch,
    cover: Option<Vec<u8>>,
) -> Result<crate::library::model::Track, String> {
    let path = Path::new(&track.path);
    let cur = read_editable_tags(path)?;

    let new_title = patch
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if cur.title.trim().is_empty() {
                track.title.clone()
            } else {
                cur.title.clone()
            }
        });
    let new_artist = patch
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if cur.artist.trim().is_empty() {
                track.artist.clone()
            } else {
                cur.artist.clone()
            }
        });
    let new_album = patch
        .album
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if cur.album.trim().is_empty() {
                track.album.clone()
            } else {
                cur.album.clone()
            }
        });

    let cover_edit = match cover {
        Some(bytes) if !bytes.is_empty() => {
            let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
                "image/png"
            } else {
                "image/jpeg"
            };
            CoverEdit::Replace {
                bytes,
                mime: mime.to_string(),
            }
        }
        _ => CoverEdit::Keep,
    };
    let has_art_after = match &cover_edit {
        CoverEdit::Replace { .. } => true,
        CoverEdit::Keep => track.has_art || cur.cover_bytes.is_some(),
        CoverEdit::Remove => false,
    };

    write_track_tags(
        path,
        &TrackTagEdit {
            title: new_title.clone(),
            artist: new_artist.clone(),
            album: new_album.clone(),
            cover: cover_edit,
        },
    )?;

    if patch.year.is_some() || patch.track_number.is_some() {
        if let Ok(mut tf) = Probe::open(path).and_then(|p| p.read()) {
            let tag_opt = if tf.primary_tag().is_some() {
                tf.primary_tag_mut()
            } else {
                tf.first_tag_mut()
            };
            if let Some(tag) = tag_opt {
                if let Some(y) = patch.year {
                    tag.set_year(y);
                }
                if let Some(n) = patch.track_number {
                    tag.set_track(n);
                }
                let _ = tf.save_to_path(path, WriteOptions::default());
            }
        }
    }

    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    db.update_track_plugin_metadata(
        track.id,
        &new_title,
        &new_artist,
        &new_album,
        patch.year,
        patch.track_number,
        has_art_after,
        meta.len(),
        mtime,
    )
    .map_err(|e| format!("Tags saved to file, but DB update failed: {e}"))?;

    let mut updated = track.clone();
    updated.title = new_title;
    updated.artist = new_artist;
    updated.album = new_album;
    if let Some(y) = patch.year {
        updated.year = y;
    }
    if let Some(n) = patch.track_number {
        updated.track_number = n;
    }
    updated.has_art = has_art_after;
    updated.file_size = meta.len();
    Ok(updated)
}

/// Blocking: Deezer lookup, download cover, repair file and DB. `Ok(None)` = no confident match.
pub fn fix_artwork_and_album(
    db: &crate::library::db::Database,
    track: &crate::library::model::Track,
) -> Result<Option<String>, String> {
    let Some(e) = crate::streams::deezer::enrich_track_meta(&track.artist, &track.title, track.duration_secs)
    else {
        return Ok(None);
    };
    let Some(cover) = crate::library::art_fetcher::download_image_bytes(&e.cover_url) else {
        return Ok(None);
    };
    apply_album_and_cover(db, track.id, Path::new(&track.path), &e.album, cover)?;
    Ok(Some(e.album))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::db::Database;
    use crate::library::model::Track;

    fn write_test_wav(path: &Path, secs: u32) {
        let sample_rate: u32 = 8000;
        let channels: u16 = 1;
        let bits: u16 = 8;
        let num_samples = sample_rate * secs;
        let data_size = num_samples * channels as u32 * (bits as u32 / 8);
        let riff_size: u32 = 36 + data_size;
        let mut buf = Vec::with_capacity(44 + data_size as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&bits.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_size.to_le_bytes());
        buf.resize(44 + data_size as usize, 128);
        fs::write(path, buf).unwrap();
    }

    fn make_png_bytes(r: u8, g: u8, b: u8, dim: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(dim, dim);
        for p in img.pixels_mut() {
            *p = image::Rgba([r, g, b, 255]);
        }
        let mut cur = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        cur.into_inner()
    }

    #[test]
    fn test_write_read_replace_and_remove_track_tags_with_lofty() {
        let dir = tempfile::TempDir::new().unwrap();
        let wav_path = dir.path().join("sample.wav");
        write_test_wav(&wav_path, 2);

        let png1 = make_png_bytes(220, 40, 40, 32);
        write_track_tags(
            &wav_path,
            &TrackTagEdit {
                title: "夜に駆ける".to_string(),
                artist: "YOASOBI".to_string(),
                album: "THE BOOK".to_string(),
                cover: CoverEdit::Replace {
                    bytes: png1.clone(),
                    mime: "image/png".to_string(),
                },
            },
        )
        .expect("write tags");

        let read1 = read_editable_tags(&wav_path).expect("read back");
        assert_eq!(read1.title, "夜に駆ける");
        assert_eq!(read1.artist, "YOASOBI");
        assert_eq!(read1.album, "THE BOOK");
        assert_eq!(read1.cover_bytes.as_deref(), Some(png1.as_slice()));
        assert_eq!(read1.cover_dims, Some((32, 32)));

        // Replace cover and clear album -> ensures old CoverFront removed and ALBUM cleared
        let png2 = make_png_bytes(40, 180, 220, 16);
        write_track_tags(
            &wav_path,
            &TrackTagEdit {
                title: "Edited Title".to_string(),
                artist: "Edited Artist".to_string(),
                album: "".to_string(),
                cover: CoverEdit::Replace {
                    bytes: png2.clone(),
                    mime: "image/png".to_string(),
                },
            },
        )
        .expect("replace cover");

        let tagged = Probe::open(&wav_path).unwrap().read().unwrap();
        let front_count: usize = tagged
            .tags()
            .iter()
            .flat_map(|t| t.pictures())
            .filter(|p| p.pic_type() == PictureType::CoverFront)
            .count();
        assert_eq!(front_count, 1);
        let read2 = read_editable_tags(&wav_path).unwrap();
        assert_eq!(read2.title, "Edited Title");
        assert_eq!(read2.artist, "Edited Artist");
        assert_eq!(read2.album, "");
        assert_eq!(read2.cover_bytes.as_deref(), Some(png2.as_slice()));

        // Remove cover
        write_track_tags(
            &wav_path,
            &TrackTagEdit {
                title: "Edited Title".to_string(),
                artist: "Edited Artist".to_string(),
                album: "Fixed Album".to_string(),
                cover: CoverEdit::Remove,
            },
        )
        .expect("remove cover");
        let read3 = read_editable_tags(&wav_path).unwrap();
        assert_eq!(read3.album, "Fixed Album");
        assert!(read3.cover_bytes.is_none());
    }

    #[test]
    fn test_apply_album_and_cover_replaces_cover_and_updates_db() {
        let dir = tempfile::TempDir::new().unwrap();
        let wav = dir.path().join("song.wav");
        write_test_wav(&wav, 2);
        let playlist_cover = make_png_bytes(200, 0, 0, 16);
        let real_cover = make_png_bytes(0, 0, 200, 24);
        write_track_tags(
            &wav,
            &TrackTagEdit {
                title: "Heaven Knows I'm Miserable Now".into(),
                artist: "The Smiths".into(),
                album: "My Playlist".into(),
                cover: CoverEdit::Replace { bytes: playlist_cover, mime: "image/png".into() },
            },
        )
        .unwrap();

        let db = Database::open_at(&dir.path().join("lib.db")).unwrap();
        let id = db
            .upsert_track(&Track {
                path: wav.to_string_lossy().to_string(),
                title: "Heaven Knows I'm Miserable Now".into(),
                artist: "The Smiths".into(),
                album: "My Playlist".into(),
                ..Default::default()
            })
            .unwrap();

        apply_album_and_cover(&db, id, &wav, "Hatful of Hollow", real_cover.clone()).unwrap();

        let tags = read_editable_tags(&wav).unwrap();
        assert_eq!(tags.album, "Hatful of Hollow");
        assert_eq!(tags.title, "Heaven Knows I'm Miserable Now");
        assert_eq!(tags.cover_bytes.as_deref(), Some(real_cover.as_slice()));
        let row = db.get_track_by_id(id).unwrap().unwrap();
        assert_eq!(row.album, "Hatful of Hollow");
        assert!(row.has_art);
    }

    #[test]
    fn test_db_update_track_metadata_preserves_user_stats_and_offsets() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open_at(&dir.path().join("lib.db")).unwrap();

        let track = Track {
            id: 0,
            path: dir.path().join("song.flac").to_string_lossy().to_string(),
            title: "Original".to_string(),
            artist: "Orig Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: 180.0,
            added_at: 1_700_000_123.0,
            ..Default::default()
        };
        let track_id = db.upsert_track(&track).unwrap();
        db.increment_play_count(track_id).unwrap();
        db.toggle_favorite(track_id).unwrap();
        db.set_track_lyrics_offset(&track.path, 350).unwrap();

        db.update_track_metadata(
            track_id,
            "New Title",
            "New Artist",
            "New Album",
            true,
            99_999,
            1_700_000_999.0,
        )
        .unwrap();

        let updated = db.get_track_by_path(&track.path).unwrap().unwrap();
        assert_eq!(updated.title, "New Title");
        assert_eq!(updated.artist, "New Artist");
        assert_eq!(updated.album, "New Album");
        assert!(updated.has_art);
        assert_eq!(updated.file_size, 99_999);
        assert_eq!(updated.play_count, 1);
        assert!(updated.favorite);
        assert!((updated.added_at - 1_700_000_123.0).abs() < 1e-3);
        assert_eq!(db.get_track_lyrics_offset(&track.path).unwrap(), 350);
    }
}
