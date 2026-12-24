//! Shared variant-tag detection, studio-version candidate scoring, and query planning.
//!
//! Used by both stream resolution (YouTube Data API & keyless yt-dlp) and LRCLIB lyrics ranking
//! so studio tracks prefer `- Topic` / `Official Audio` uploads over live concerts, covers,
//! remixes, or mismatched-length cuts while still honoring explicitly requested variants.

use crate::streams::matcher::{normalize_string, primary_artist};
use crate::streams::playback::YouTubeAlternativeMatch;
use crate::streams::provider::StreamTrack;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Canonical strong variant categories that indicate a non-studio recording or edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StrongVariant {
    Live,
    Concert,
    Tour,
    Festival,
    FirstTake,
    Acoustic,
    Remix,
    Cover,
    Karaoke,
    Instrumental,
    SpedUp,
    Slowed,
    Nightcore,
    Piano,
    TvSize,
    ShortVer,
    OneHour,
    Extended,
    Mashup,
    Reaction,
    Bootleg,
    Fancam,
    Stage,
    Reverb,
    EightD,
}

impl StrongVariant {
    /// Short, monochrome UI badge label for this variant.
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Concert => "Concert",
            Self::Tour => "Tour",
            Self::Festival => "Festival",
            Self::FirstTake => "First Take",
            Self::Acoustic => "Acoustic",
            Self::Remix => "Remix",
            Self::Cover => "Cover",
            Self::Karaoke => "Karaoke",
            Self::Instrumental => "Instrumental",
            Self::SpedUp => "Sped Up",
            Self::Slowed => "Slowed",
            Self::Nightcore => "Nightcore",
            Self::Piano => "Piano",
            Self::TvSize => "TV Size",
            Self::ShortVer => "Short",
            Self::OneHour => "1 Hour",
            Self::Extended => "Extended",
            Self::Mashup => "Mashup",
            Self::Reaction => "Reaction",
            Self::Bootleg => "Bootleg",
            Self::Fancam => "Fancam",
            Self::Stage => "Stage",
            Self::Reverb => "Reverb",
            Self::EightD => "8D",
        }
    }
}

const ASCII_STRONG_VARIANTS: &[(&str, StrongVariant)] = &[
    ("the first take", StrongVariant::FirstTake),
    ("first take", StrongVariant::FirstTake),
    ("live", StrongVariant::Live),
    ("concert", StrongVariant::Concert),
    ("tour", StrongVariant::Tour),
    ("festival", StrongVariant::Festival),
    ("acoustic", StrongVariant::Acoustic),
    ("unplugged", StrongVariant::Acoustic),
    ("remix", StrongVariant::Remix),
    ("cover", StrongVariant::Cover),
    ("karaoke", StrongVariant::Karaoke),
    ("off vocal", StrongVariant::Karaoke),
    ("instrumental", StrongVariant::Instrumental),
    ("sped up", StrongVariant::SpedUp),
    ("speed up", StrongVariant::SpedUp),
    ("slowed", StrongVariant::Slowed),
    ("nightcore", StrongVariant::Nightcore),
    ("piano", StrongVariant::Piano),
    ("tv size", StrongVariant::TvSize),
    ("short ver", StrongVariant::ShortVer),
    ("1 hour", StrongVariant::OneHour),
    ("10 hours", StrongVariant::OneHour),
    ("extended", StrongVariant::Extended),
    ("mashup", StrongVariant::Mashup),
    ("reaction", StrongVariant::Reaction),
    ("bootleg", StrongVariant::Bootleg),
    ("fancam", StrongVariant::Fancam),
    ("stage", StrongVariant::Stage),
    ("reverb", StrongVariant::Reverb),
    ("8d", StrongVariant::EightD),
];

const CJK_STRONG_VARIANTS: &[(&str, StrongVariant)] = &[
    ("ライブ", StrongVariant::Live),
    ("生放送", StrongVariant::Live),
    ("公演", StrongVariant::Concert),
    ("歌ってみた", StrongVariant::Cover),
    ("弾き語り", StrongVariant::Cover),
    ("カバー", StrongVariant::Cover),
    ("オフボーカル", StrongVariant::Karaoke),
    ("カラオケ", StrongVariant::Karaoke),
    ("ピアノ", StrongVariant::Piano),
    ("リミックス", StrongVariant::Remix),
];

const SOFT_MV_KEYWORDS: &[&str] = &[
    "official music video",
    "music video",
    "official video",
    "official mv",
    "lyric video",
    "visualizer",
    "m/v",
    "mv",
];

#[inline]
fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x309F // Hiragana
            | 0x30A0..=0x30FF // Katakana
            | 0x3400..=0x4DBF // CJK Unified Ext A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul Syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFF65..=0xFF9F // Halfwidth Katakana
    )
}

/// Latin/digit word character check used for ASCII word-boundary matching.
/// CJK characters count as boundaries so `"廻廻奇譚MV"` matches `"mv"`, while
/// `"Alive"`, `"Oliver"`, `"Deliver"`, and `"Detour"` do NOT match `"live"` or `"tour"`.
#[inline]
fn is_latin_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || (c.is_alphabetic() && !is_cjk_char(c))
}

/// Checks whether an ASCII `keyword` appears in `haystack_lower` at non-alphanumeric word boundaries.
pub fn contains_ascii_word_boundary(haystack_lower: &str, keyword: &str) -> bool {
    if keyword.is_empty() {
        return false;
    }
    for (idx, _) in haystack_lower.match_indices(keyword) {
        let before_ok = haystack_lower[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !is_latin_word_char(c));
        let after_ok = haystack_lower[idx + keyword.len()..]
            .chars()
            .next()
            .is_none_or(|c| !is_latin_word_char(c));
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

/// Detect all strong variant tags in `text` (ASCII word-boundary + CJK substring).
pub fn detect_strong_variants(text: &str) -> Vec<StrongVariant> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let lower = text.to_lowercase();
    let mut found = Vec::new();

    for &(kw, variant) in ASCII_STRONG_VARIANTS {
        if contains_ascii_word_boundary(&lower, kw) && !found.contains(&variant) {
            found.push(variant);
        }
    }
    for &(kw, variant) in CJK_STRONG_VARIANTS {
        if text.contains(kw) && !found.contains(&variant) {
            found.push(variant);
        }
    }
    found
}

/// Detect all strong variant tags across two fields (e.g. `title` and `album`).
pub fn detect_strong_variants_in_pair(primary: &str, secondary: &str) -> Vec<StrongVariant> {
    let mut found = detect_strong_variants(primary);
    for v in detect_strong_variants(secondary) {
        if !found.contains(&v) {
            found.push(v);
        }
    }
    found
}

/// Returns true if `title` or `album` explicitly requests any strong variant.
pub fn has_any_strong_variant(title: &str, album: &str) -> bool {
    !detect_strong_variants_in_pair(title, album).is_empty()
}

/// Returns true if `text` contains a soft MV / video / visualizer tag.
pub fn detect_soft_mv_variants(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    SOFT_MV_KEYWORDS
        .iter()
        .any(|kw| contains_ascii_word_boundary(&lower, kw))
}

/// Returns strong variants present in `candidate_text` that are NOT requested in `target_title`/`target_album`.
pub fn unrequested_strong_variants(
    target_title: &str,
    target_album: &str,
    candidate_text: &str,
) -> Vec<StrongVariant> {
    let requested = detect_strong_variants_in_pair(target_title, target_album);
    detect_strong_variants(candidate_text)
        .into_iter()
        .filter(|v| !requested.contains(v))
        .collect()
}

/// Returns strong variants present in BOTH the target (`target_title`/`target_album`) and `candidate_text`.
pub fn matching_strong_variants(
    target_title: &str,
    target_album: &str,
    candidate_text: &str,
) -> Vec<StrongVariant> {
    let requested = detect_strong_variants_in_pair(target_title, target_album);
    if requested.is_empty() {
        return Vec::new();
    }
    detect_strong_variants(candidate_text)
        .into_iter()
        .filter(|v| requested.contains(v))
        .collect()
}

// ---------------------------------------------------------------------------
// Query Planning
// ---------------------------------------------------------------------------

/// Two-stage query plan for studio-first stream resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionQueryPlan {
    pub primary: String,
    pub fallback: Option<String>,
    pub requested_variant: bool,
}

fn clean_query_piece(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = collapsed.to_lowercase();
    if matches!(
        lower.as_str(),
        "" | "unknown artist" | "unknown title" | "unknown album"
    ) {
        String::new()
    } else {
        collapsed
    }
}

/// Build the primary (and optional fallback) search query for resolving a track's audio stream.
///
/// - When `title` and `album` contain NO strong variant tags, appends `"official audio"` first and
///   provides the plain `"{artist} {title}"` fallback query.
/// - When an explicit strong variant is requested (e.g. `"Live"`, `"Acoustic"`, `"Remix"`), runs
///   the plain query directly so `"official audio"` does not hide the requested version.
pub fn build_version_queries(artist: &str, title: &str, album: &str) -> VersionQueryPlan {
    let clean_artist = clean_query_piece(artist);
    let clean_title = clean_query_piece(title);

    let base = match (clean_artist.is_empty(), clean_title.is_empty()) {
        (true, true) => String::new(),
        (true, false) => clean_title,
        (false, true) => clean_artist,
        (false, false) => format!("{clean_artist} {clean_title}"),
    };

    let requested_variant = has_any_strong_variant(title, album);
    if base.is_empty() || requested_variant {
        VersionQueryPlan {
            primary: base,
            fallback: None,
            requested_variant,
        }
    } else {
        VersionQueryPlan {
            primary: format!("{base} official audio"),
            fallback: Some(base),
            requested_variant: false,
        }
    }
}

/// Returns true when the primary query produced no high-confidence match and the fallback query
/// should be attempted once.
pub fn should_fallback_version_search(ranked: &[ScoredVersionCandidate]) -> bool {
    match ranked.first() {
        None => true,
        Some(top) => top.low_confidence || top.score < 35.0,
    }
}

// ---------------------------------------------------------------------------
// Studio-Version Scorer & Ranker
// ---------------------------------------------------------------------------

/// Target track metadata used to score stream candidates.
#[derive(Debug, Clone, Copy)]
pub struct VersionTarget<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration_secs: f64,
}

impl<'a> VersionTarget<'a> {
    pub fn from_stream_track(track: &'a StreamTrack) -> Self {
        Self {
            title: &track.title,
            artist: &track.artist,
            album: &track.album,
            duration_secs: track.duration_secs,
        }
    }
}

/// A scored, UI-ready version candidate for automatic selection and the `Switch Version` popover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredVersionCandidate {
    pub candidate: YouTubeAlternativeMatch,
    pub score: f64,
    pub duration_delta_secs: Option<f64>,
    pub badges: Vec<String>,
    pub low_confidence: bool,
    pub candidate_index: usize,
}

fn is_placeholder_album(album: &str, norm_title: &str) -> bool {
    let norm = normalize_string(album);
    norm.is_empty()
        || norm == norm_title
        || matches!(
            norm.as_str(),
            "unknown album" | "youtube music" | "youtube" | "single" | "ep"
        )
}

fn push_badge(badges: &mut Vec<String>, label: &str) {
    if badges.len() < 2 && !badges.iter().any(|b| b == label) {
        badges.push(label.to_string());
    }
}

/// Pure, deterministic studio-version scorer for a single candidate.
pub fn score_version_candidate(
    target: &VersionTarget<'_>,
    candidate: &YouTubeAlternativeMatch,
    candidate_index: usize,
) -> ScoredVersionCandidate {
    let s_title = normalize_string(target.title);
    let s_artist = normalize_string(target.artist);
    let s_primary = primary_artist(target.artist);

    let c_title = normalize_string(&candidate.title);
    let c_channel = normalize_string(&candidate.channel_title);

    let mut score = 0.0_f64;
    let mut low_confidence = false;
    let mut badges = Vec::with_capacity(2);

    // 1. Text similarity on title and artist (CJK-safe, punctuation-free)
    if !s_title.is_empty() && !c_title.is_empty() {
        if s_title == c_title {
            score += 55.0;
        } else if c_title.contains(&s_title) || s_title.contains(&c_title) {
            score += 34.0;
        } else {
            let s_tokens: Vec<&str> = s_title.split_whitespace().collect();
            let c_tokens: Vec<&str> = c_title.split_whitespace().collect();
            if !s_tokens.is_empty() && !c_tokens.is_empty() {
                let overlap = s_tokens.iter().filter(|t| c_tokens.contains(t)).count();
                if overlap > 0 {
                    score += (overlap as f64 / s_tokens.len() as f64) * 30.0;
                }
            }
        }
    }

    let artist_matches = (!s_artist.is_empty()
        && (c_channel.contains(&s_artist) || c_title.contains(&s_artist)))
        || (!s_primary.is_empty()
            && (c_channel.contains(&s_primary) || c_title.contains(&s_primary)))
        || (s_primary.chars().count() >= 3
            && (c_channel.replace(' ', "").contains(&s_primary.replace(' ', ""))
                || c_title.replace(' ', "").contains(&s_primary.replace(' ', ""))));
    if artist_matches {
        score += 32.0;
    } else if !s_artist.is_empty() {
        let s_art_tokens: Vec<&str> = s_artist.split_whitespace().collect();
        let c_combined_tokens: Vec<&str> = c_channel
            .split_whitespace()
            .chain(c_title.split_whitespace())
            .collect();
        if !s_art_tokens.is_empty() && !c_combined_tokens.is_empty() {
            let overlap = s_art_tokens
                .iter()
                .filter(|t| c_combined_tokens.contains(t))
                .count();
            if overlap > 0 {
                score += (overlap as f64 / s_art_tokens.len() as f64) * 20.0;
            }
        }
    }

    // 2. Variant detection (strong unwanted variants vs requested variants vs soft MV)
    let requested_strong = detect_strong_variants_in_pair(target.title, target.album);
    let title_strong = detect_strong_variants(&candidate.title);
    let artist_strong = detect_strong_variants(target.artist);
    let channel_strong = detect_strong_variants(&candidate.channel_title);

    let mut cand_strong = title_strong.clone();
    for v in channel_strong {
        // Ignore words that are part of the artist's own name (e.g. a band containing "Live")
        if !artist_strong.contains(&v) && !cand_strong.contains(&v) {
            cand_strong.push(v);
        }
    }

    let unrequested: Vec<StrongVariant> = cand_strong
        .iter()
        .copied()
        .filter(|v| !requested_strong.contains(v))
        .collect();
    let matched_strong: Vec<StrongVariant> = cand_strong
        .iter()
        .copied()
        .filter(|v| requested_strong.contains(v))
        .collect();

    if !unrequested.is_empty() {
        score -= 85.0;
        low_confidence = true;
    } else if !matched_strong.is_empty() {
        score += 28.0;
    }

    let target_soft_mv =
        detect_soft_mv_variants(target.title) || detect_soft_mv_variants(target.album);
    let cand_soft_mv = detect_soft_mv_variants(&candidate.title);
    if cand_soft_mv {
        if target_soft_mv {
            score += 10.0;
        } else {
            score -= 12.0;
        }
    }

    // 3. Studio signals
    let cand_channel_lower = candidate.channel_title.trim().to_lowercase();
    let cand_title_lower = candidate.title.to_lowercase();
    let cand_desc_trimmed = candidate
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    let cand_desc_lower = cand_desc_trimmed.to_lowercase();

    let is_topic = cand_channel_lower.ends_with(" - topic");
    if is_topic {
        score += 48.0;
        push_badge(&mut badges, "Topic");
    }

    let is_provided = cand_desc_lower.starts_with("provided to youtube by");
    if is_provided {
        score += 36.0;
        push_badge(&mut badges, "Topic");
    }

    let channel_is_official_artist = cand_channel_lower.contains("vevo")
        || (!s_artist.is_empty() && c_channel == s_artist)
        || (!s_primary.is_empty() && c_channel == s_primary);
    if channel_is_official_artist {
        score += 16.0;
    }

    let has_official_audio = cand_title_lower.contains("official audio");
    let has_standalone_audio = contains_ascii_word_boundary(&cand_title_lower, "audio");
    if unrequested.is_empty() {
        if has_official_audio {
            score += 24.0;
            push_badge(&mut badges, "Audio");
        } else if has_standalone_audio {
            score += 12.0;
            push_badge(&mut badges, "Audio");
        }
    }

    if !is_placeholder_album(target.album, &s_title) {
        let norm_album = normalize_string(target.album);
        let norm_desc = if cand_desc_trimmed.is_empty() {
            String::new()
        } else {
            normalize_string(cand_desc_trimmed)
        };
        if !norm_album.is_empty()
            && (c_title.contains(&norm_album) || norm_desc.contains(&norm_album))
        {
            score += 10.0;
        }
    }

    // Variant badges (up to 2 total, crisp monochrome labels)
    for v in &unrequested {
        push_badge(&mut badges, v.badge_label());
    }
    for v in &matched_strong {
        push_badge(&mut badges, v.badge_label());
    }
    if cand_soft_mv {
        push_badge(&mut badges, "MV");
    }

    // 4. Duration closeness when both durations are known
    let duration_delta_secs = if target.duration_secs > 0.0 && candidate.duration_secs > 0.0 {
        let signed = candidate.duration_secs - target.duration_secs;
        let abs_delta = signed.abs();
        if abs_delta <= 3.0 {
            score += 45.0;
        } else if abs_delta <= 8.0 {
            score += 28.0;
        } else if abs_delta <= 15.0 {
            score += 8.0;
        } else if abs_delta <= 20.0 {
            score -= 10.0;
        } else {
            score += -30.0 - (abs_delta - 20.0).min(180.0) * 1.5;
            if abs_delta > 30.0 {
                score -= 25.0;
                low_confidence = true;
            }
        }
        Some(signed)
    } else {
        None
    };

    ScoredVersionCandidate {
        candidate: candidate.clone(),
        score,
        duration_delta_secs,
        badges,
        low_confidence,
        candidate_index,
    }
}

/// Deduplicate candidates by `video_id`, score them, and return sorted descending by score
/// with deterministic original-index tie-breaking.
pub fn rank_version_candidates(
    target: &VersionTarget<'_>,
    candidates: &[YouTubeAlternativeMatch],
) -> Vec<ScoredVersionCandidate> {
    let mut seen = HashSet::with_capacity(candidates.len());
    let mut scored = Vec::with_capacity(candidates.len());

    for (idx, cand) in candidates.iter().enumerate() {
        let id = cand.video_id.trim();
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        scored.push(score_version_candidate(target, cand, idx));
    }

    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.candidate_index.cmp(&b.candidate_index))
    });

    scored
}

/// Format a signed duration delta in seconds as a compact string (`+2s`, `-18s`, `0s`).
pub fn format_duration_delta(delta_secs: f64) -> String {
    let rounded = delta_secs.round() as i64;
    if rounded > 0 {
        format!("+{rounded}s")
    } else if rounded < 0 {
        format!("{rounded}s")
    } else {
        "0s".to_string()
    }
}

/// Format seconds as `MM:SS` (or `--:--` when unknown/zero).
pub fn format_duration_mmss(duration_secs: f64) -> String {
    if duration_secs <= 0.0 || !duration_secs.is_finite() {
        return "--:--".to_string();
    }
    let total = duration_secs.round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_word_boundary_safety_for_live_and_tour() {
        assert!(detect_strong_variants("Alive").is_empty());
        assert!(detect_strong_variants("Oliver Twist").is_empty());
        assert!(detect_strong_variants("Deliver Us").is_empty());
        assert!(detect_strong_variants("Detour Ahead").is_empty());

        let live_en = detect_strong_variants("Song (Live at Budokan)");
        assert!(live_en.contains(&StrongVariant::Live));

        let live_jp = detect_strong_variants("廻廻奇譚 ライブ映像");
        assert!(live_jp.contains(&StrongVariant::Live));

        let cover_jp = detect_strong_variants("アイドル 歌ってみた");
        assert!(cover_jp.contains(&StrongVariant::Cover));

        let first_take = detect_strong_variants("YOASOBI - 群青 / THE FIRST TAKE");
        assert!(first_take.contains(&StrongVariant::FirstTake));

        let tour_en = detect_strong_variants("Song [World Tour 2024]");
        assert!(tour_en.contains(&StrongVariant::Tour));
    }

    #[test]
    fn test_scoring_order_topic_beats_official_audio_beats_mv_beats_live_and_cover() {
        let target = VersionTarget {
            title: "Midnight City",
            artist: "M83",
            album: "Hurry Up, We're Dreaming",
            duration_secs: 243.0,
        };

        let topic = YouTubeAlternativeMatch::new(
            "vid_topic",
            "Midnight City",
            "M83 - Topic",
            244.0, // +1s
            None,
        )
        .with_description("Provided to YouTube by Mute\n\nMidnight City · M83\nHurry Up, We're Dreaming");

        let official_audio = YouTubeAlternativeMatch::new(
            "vid_audio",
            "M83 - Midnight City (Official Audio)",
            "M83",
            244.0, // +1s
            None,
        );

        let mv = YouTubeAlternativeMatch::new(
            "vid_mv",
            "M83 - Midnight City (Official MV)",
            "M83VEVO",
            248.0, // +5s
            None,
        );

        let live = YouTubeAlternativeMatch::new(
            "vid_live",
            "M83 - Midnight City (Live at Glastonbury)",
            "Festival Stage",
            283.0, // +40s
            None,
        );

        let cover = YouTubeAlternativeMatch::new(
            "vid_cover",
            "M83 - Midnight City (Acoustic Cover)",
            "Indie Covers",
            243.0,
            None,
        );

        let ranked = rank_version_candidates(
            &target,
            &[live.clone(), cover.clone(), mv.clone(), official_audio.clone(), topic.clone()],
        );

        let ids: Vec<&str> = ranked.iter().map(|r| r.candidate.video_id.as_str()).collect();
        assert_eq!(ids[0], "vid_topic", "Topic must rank #1: {ranked:?}");
        assert_eq!(ids[1], "vid_audio", "Official Audio must rank #2: {ranked:?}");
        assert_eq!(ids[2], "vid_mv", "MV must rank #3: {ranked:?}");
        assert!(
            ranked[2].score > ranked[3].score && ranked[3].low_confidence && ranked[4].low_confidence,
            "Live & Cover must be below MV and flagged low_confidence: {ranked:?}"
        );
    }

    #[test]
    fn test_requested_variant_boosts_matching_acoustic_version() {
        let target = VersionTarget {
            title: "Track (Acoustic)",
            artist: "Singer",
            album: "Unplugged Sessions",
            duration_secs: 200.0,
        };

        let studio = YouTubeAlternativeMatch::new(
            "vid_studio",
            "Singer - Track",
            "Singer",
            200.0,
            None,
        );
        let acoustic = YouTubeAlternativeMatch::new(
            "vid_acoustic",
            "Singer - Track (Acoustic)",
            "Singer",
            200.0,
            None,
        );

        let ranked = rank_version_candidates(&target, &[studio, acoustic]);
        assert_eq!(ranked[0].candidate.video_id, "vid_acoustic");
        assert!(!ranked[0].low_confidence);
        assert!(ranked[0].score > ranked[1].score);
    }

    #[test]
    fn test_query_builder_appends_official_audio_only_without_strong_variant() {
        let studio = build_version_queries("YOASOBI", "Idol", "THE BOOK 3");
        assert_eq!(studio.primary, "YOASOBI Idol official audio");
        assert_eq!(studio.fallback.as_deref(), Some("YOASOBI Idol"));
        assert!(!studio.requested_variant);

        let live = build_version_queries("YOASOBI", "Idol (Live at Tokyo Dome)", "");
        assert_eq!(live.primary, "YOASOBI Idol (Live at Tokyo Dome)");
        assert_eq!(live.fallback, None);
        assert!(live.requested_variant);

        let alive_ok = build_version_queries("Pearl Jam", "Alive", "Ten");
        assert_eq!(alive_ok.primary, "Pearl Jam Alive official audio");
        assert_eq!(alive_ok.fallback.as_deref(), Some("Pearl Jam Alive"));
        assert!(!alive_ok.requested_variant);
    }

    #[test]
    fn test_deterministic_tie_breaker_preserves_search_rank() {
        let target = VersionTarget {
            title: "Same",
            artist: "Artist",
            album: "",
            duration_secs: 180.0,
        };
        let a = YouTubeAlternativeMatch::new("id_a", "Artist - Same", "Channel A", 180.0, None);
        let b = YouTubeAlternativeMatch::new("id_b", "Artist - Same", "Channel B", 180.0, None);

        let ranked = rank_version_candidates(&target, &[a, b]);
        assert_eq!(ranked[0].candidate.video_id, "id_a");
        assert_eq!(ranked[1].candidate.video_id, "id_b");
    }
}
