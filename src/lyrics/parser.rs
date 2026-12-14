//! Timed lyrics model, Enhanced LRC (ELRC) + standard LRC parser, and word-timing estimator.

use std::cmp::Ordering;

/// Provenance of the currently loaded lyrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsSource {
    LocalElrc,
    LocalLrc,
    Embedded,
    DatabaseCache,
    Lrclib,
    Plugin,
    Custom,
}

impl LyricsSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalElrc => "Local .elrc",
            Self::LocalLrc => "Local .lrc",
            Self::Embedded => "Embedded",
            Self::DatabaseCache => "Cached",
            Self::Lrclib => "LRCLIB",
            Self::Plugin => "Plugin",
            Self::Custom => "Custom",
        }
    }
}

/// A single timed word or CJK glyph chunk inside a lyric line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// A single lyric line with optional end timestamp and per-word timings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    pub words: Vec<LyricWord>,
}

/// Parsed lyrics document (word-synced ELRC, line-synced LRC, or plain text fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
    pub source: LyricsSource,
    pub has_word_sync: bool,
    pub is_synced: bool,
    pub default_offset_ms: i64,
}

/// An instrumental pause window `[start_ms, end_ms]` where no vocal line is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrumentalGap {
    pub start_ms: u64,
    pub end_ms: u64,
}

const INSTRUMENTAL_GAP_MIN_MS: u64 = 5_000;
const LAST_WORD_FALLBACK_MS: u64 = 750;

/// Compute playback time in milliseconds after applying global, per-track, and `[offset:]` shifts,
/// clamping at 0 ms so negative offsets never wrap.
/// Positive `+ms` advances lyrics (fixes delayed lyrics); negative `-ms` delays lyrics.
pub fn effective_time_ms(
    position_ms: u64,
    global_offset_ms: i64,
    track_offset_ms: i64,
    default_offset_ms: i64,
) -> u64 {
    let shifted = (position_ms as i128)
        + (global_offset_ms as i128)
        + (track_offset_ms as i128)
        + (default_offset_ms as i128);
    shifted.max(0) as u64
}

impl SyncedLyrics {
    /// Construct word-timed `SyncedLyrics` from a legacy `Lyrics` struct so tests or callers
    /// that populate `player.lyrics` directly still render through `lyrics_view`.
    pub fn from_legacy(legacy: &crate::lyrics::Lyrics) -> Self {
        let src_lower = legacy.source.to_ascii_lowercase();
        let source = if src_lower.contains("elrc") {
            LyricsSource::LocalElrc
        } else if src_lower.contains("lrc") && src_lower.contains("local") {
            LyricsSource::LocalLrc
        } else if src_lower.contains("embed") {
            LyricsSource::Embedded
        } else if src_lower.contains("cache") {
            LyricsSource::DatabaseCache
        } else if src_lower.contains("custom") {
            LyricsSource::Custom
        } else if src_lower.contains("plugin") {
            LyricsSource::Plugin
        } else {
            LyricsSource::Lrclib
        };

        let mut lines: Vec<LyricLine> = legacy
            .lines
            .iter()
            .map(|l| LyricLine {
                start_ms: if legacy.is_synced { l.timestamp_ms } else { 0 },
                end_ms: None,
                text: l.text.clone(),
                words: Vec::new(),
            })
            .collect();

        if legacy.is_synced {
            lines.sort_by_key(|l| l.start_ms);
            finalize_synced_lines(&mut lines);
        }

        Self {
            lines,
            source,
            has_word_sync: false,
            is_synced: legacy.is_synced,
            default_offset_ms: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Return the active line index at `effective_ms` via binary search (`partition_point`),
    /// or `None` if `effective_ms` is before the first line or lyrics are unsynced/empty.
    pub fn active_index(&self, effective_ms: u64) -> Option<usize> {
        if !self.is_synced || self.lines.is_empty() {
            return None;
        }
        let pos = self.lines.partition_point(|l| l.start_ms <= effective_ms);
        if pos == 0 {
            None
        } else {
            Some(pos - 1)
        }
    }

    /// Detect if `effective_ms` falls inside an instrumental gap (> 5,000 ms) either before
    /// the first lyric line or between the current line's vocal end and the next line's start.
    pub fn instrumental_gap(&self, effective_ms: u64) -> Option<InstrumentalGap> {
        if !self.is_synced || self.lines.is_empty() {
            return None;
        }
        let first_start = self.lines[0].start_ms;
        if effective_ms < first_start {
            return (first_start > INSTRUMENTAL_GAP_MIN_MS).then_some(InstrumentalGap {
                start_ms: 0,
                end_ms: first_start,
            });
        }
        let idx = self.active_index(effective_ms)?;
        let next_start = self.lines.get(idx + 1).map(|l| l.start_ms)?;
        let line_end = self.lines[idx].end_ms?;
        if next_start > line_end
            && next_start - line_end > INSTRUMENTAL_GAP_MIN_MS
            && effective_ms >= line_end
            && effective_ms < next_start
        {
            Some(InstrumentalGap {
                start_ms: line_end,
                end_ms: next_start,
            })
        } else {
            None
        }
    }
}

/// Parse standard LRC, Enhanced LRC (ELRC `<mm:ss.xx>`), or plain text into `SyncedLyrics`.
pub fn parse_lyrics(raw: &str, source: LyricsSource) -> SyncedLyrics {
    let mut default_offset_ms: i64 = 0;
    let mut parsed_lines: Vec<LyricLine> = Vec::new();
    let mut has_word_sync = false;

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(offset) = parse_offset_tag(trimmed) {
            default_offset_ms = offset;
            continue;
        }
        if is_metadata_tag(trimmed) {
            continue;
        }

        let (timestamps, remainder) = extract_leading_timestamps(trimmed);
        if timestamps.is_empty() {
            continue;
        }

        let body = remainder.trim();
        let (clean_text, parsed_words) = parse_elrc_words(body);
        if !parsed_words.is_empty() {
            has_word_sync = true;
        }

        for ts in timestamps {
            let words = if parsed_words.is_empty() {
                Vec::new()
            } else {
                // Rebase ELRC words only when a line has a single timestamp; for repeated lines
                // without per-occurrence word tags, keep parsed words intact for primary ts.
                parsed_words.clone()
            };
            parsed_lines.push(LyricLine {
                start_ms: ts,
                end_ms: None,
                text: clean_text.clone(),
                words,
            });
        }
    }

    if parsed_lines.is_empty() {
        let plain_lines: Vec<LyricLine> = raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !is_metadata_tag(l) && parse_offset_tag(l).is_none())
            .map(|l| LyricLine {
                start_ms: 0,
                end_ms: None,
                text: l.to_string(),
                words: Vec::new(),
            })
            .collect();

        return SyncedLyrics {
            lines: plain_lines,
            source,
            has_word_sync: false,
            is_synced: false,
            default_offset_ms,
        };
    }

    parsed_lines.sort_by(|a, b| match a.start_ms.cmp(&b.start_ms) {
        Ordering::Equal => b.words.len().cmp(&a.words.len()),
        other => other,
    });
    finalize_synced_lines(&mut parsed_lines);

    SyncedLyrics {
        lines: parsed_lines,
        source,
        has_word_sync,
        is_synced: true,
        default_offset_ms,
    }
}

/// Populate `end_ms` (clamped across > 5s instrumental gaps) and estimate words
/// for any line that does not already carry explicit ELRC word timestamps.
fn finalize_synced_lines(lines: &mut [LyricLine]) {
    let len = lines.len();
    for i in 0..len {
        let next_start = lines.get(i + 1).map(|l| l.start_ms);
        let line_start = lines[i].start_ms;

        let computed_end = if lines[i].text.trim().is_empty() && lines[i].words.is_empty() {
            line_start
        } else if let Some(last_word) = lines[i].words.last() {
            let natural_end = last_word
                .end_ms
                .max(line_start.saturating_add(LAST_WORD_FALLBACK_MS));
            match next_start {
                Some(ns) if ns > line_start => natural_end.min(ns),
                _ => natural_end,
            }
        } else {
            let natural_end = line_start.saturating_add(estimate_natural_line_ms(&lines[i].text));
            match next_start {
                Some(ns) if ns <= line_start => line_start,
                Some(ns) if ns.saturating_sub(natural_end) > INSTRUMENTAL_GAP_MIN_MS => natural_end,
                Some(ns) => ns,
                None => natural_end,
            }
        };

        if let Some(last_word) = lines[i].words.last_mut() {
            if let Some(ns) = next_start {
                if ns <= last_word.end_ms && ns >= last_word.start_ms {
                    last_word.end_ms = ns.max(last_word.start_ms.saturating_add(1));
                }
            }
        }

        lines[i].end_ms = Some(computed_end);
        if lines[i].words.is_empty() && !lines[i].text.trim().is_empty() {
            lines[i].words = estimate_word_timings(&lines[i], next_start);
        }
    }
}

/// Estimate weighted word/chunk timings for a lyric line without explicit ELRC word tags.
/// Uses character count + punctuation pause weights so word highlighting matches natural phrasing.
pub fn estimate_word_timings(line: &LyricLine, next_start_ms: Option<u64>) -> Vec<LyricWord> {
    if !line.words.is_empty() {
        return line.words.clone();
    }
    let text = line.text.trim();
    if text.is_empty() {
        return Vec::new();
    }

    let chunks = split_word_and_cjk_chunks(text);
    if chunks.is_empty() {
        return Vec::new();
    }

    let end_ms = line
        .end_ms
        .filter(|&e| e > line.start_ms)
        .or_else(|| {
            next_start_ms.and_then(|ns| {
                if ns <= line.start_ms {
                    None
                } else {
                    let natural_end =
                        line.start_ms.saturating_add(estimate_natural_line_ms(text));
                    if ns.saturating_sub(natural_end) > INSTRUMENTAL_GAP_MIN_MS {
                        Some(natural_end)
                    } else {
                        Some(ns)
                    }
                }
            })
        })
        .unwrap_or_else(|| line.start_ms.saturating_add(estimate_natural_line_ms(text)));

    let total_ms = end_ms.saturating_sub(line.start_ms).max(1) as f64;
    let weights: Vec<f64> = chunks.iter().map(|c| chunk_weight(c)).collect();
    let total_weight: f64 = weights.iter().sum::<f64>().max(1.0);

    let mut out = Vec::with_capacity(chunks.len());
    let mut cursor = line.start_ms;
    let mut acc_weight = 0.0_f64;

    for (idx, (chunk, w)) in chunks.into_iter().zip(weights).enumerate() {
        acc_weight += w;
        let word_end = if idx + 1 == out.capacity() {
            end_ms.max(cursor.saturating_add(1))
        } else {
            let target = line.start_ms + ((acc_weight / total_weight) * total_ms).round() as u64;
            target.clamp(cursor, end_ms)
        };
        out.push(LyricWord {
            start_ms: cursor,
            end_ms: word_end.max(cursor),
            text: chunk,
        });
        cursor = word_end;
    }

    out
}

fn estimate_natural_line_ms(text: &str) -> u64 {
    let char_count = text.chars().filter(|c| !c.is_whitespace()).count() as u64;
    (char_count.saturating_mul(145).saturating_add(1_100)).clamp(2_200, 7_500)
}

fn chunk_weight(chunk: &str) -> f64 {
    let trimmed = chunk.trim();
    let char_weight = trimmed.chars().count().max(1) as f64;
    let pause = match trimmed.chars().last() {
        Some(',' | ';' | ':' | '、') => 1.5,
        Some('.' | '!' | '?' | '。' | '！' | '？' | '—') => 2.5,
        _ => 0.0,
    };
    char_weight + pause
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF // Hiragana + Katakana
        | 0x3400..=0x4DBF // CJK Ext A
        | 0x4E00..=0x9FFF // CJK Unified
        | 0xAC00..=0xD7AF // Hangul
        | 0xF900..=0xFAFF // CJK Compatibility
    )
}

/// Split `text` into word tokens preserving trailing whitespace, further splitting long CJK runs
/// into 1-2 character segments so non-space-delimited languages sweep smoothly.
fn split_word_and_cjk_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut in_whitespace = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            current.push(ch);
            in_whitespace = true;
        } else {
            if in_whitespace && !current.is_empty() {
                push_cjk_split(&current, &mut chunks);
                current.clear();
            }
            in_whitespace = false;
            current.push(ch);
        }
    }
    if !current.is_empty() {
        push_cjk_split(&current, &mut chunks);
    }
    chunks
}

fn push_cjk_split(token: &str, out: &mut Vec<String>) {
    let cjk_count = token.chars().filter(|&c| is_cjk(c)).count();
    if cjk_count <= 2 {
        out.push(token.to_string());
        return;
    }
    let mut buf = String::new();
    let mut count = 0usize;
    for ch in token.chars() {
        buf.push(ch);
        if !ch.is_whitespace() {
            count += 1;
        }
        if count >= 2 && is_cjk(ch) {
            out.push(std::mem::take(&mut buf));
            count = 0;
        }
    }
    if !buf.is_empty() {
        if let Some(last) = out.last_mut() {
            if buf.chars().all(|c| c.is_whitespace()) {
                last.push_str(&buf);
                return;
            }
        }
        out.push(buf);
    }
}

fn parse_elrc_words(body: &str) -> (String, Vec<LyricWord>) {
    let mut clean = String::with_capacity(body.len());
    let mut raw_segments: Vec<(u64, String)> = Vec::new();
    let mut rest = body;
    let mut current_ts: Option<u64> = None;
    let mut found_tag = false;

    while let Some(open) = rest.find('<') {
        let before = &rest[..open];
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('>') {
            let tag = &after_open[..close];
            if let Some(ts) = parse_timestamp(tag) {
                found_tag = true;
                if let Some(ts_prev) = current_ts {
                    let seg = strip_redundant_tag_space(before, raw_segments.is_empty(), clean.ends_with(char::is_whitespace));
                    clean.push_str(seg);
                    if !seg.is_empty() {
                        raw_segments.push((ts_prev, seg.to_string()));
                    }
                } else if !before.trim().is_empty() {
                    clean.push_str(before);
                    raw_segments.push((ts, before.to_string()));
                }
                current_ts = Some(ts);
                rest = &after_open[close + 1..];
                continue;
            }
        }
        // Not a valid ELRC timestamp tag; copy literally through '<'.
        let up_to_next = open + 1;
        clean.push_str(&rest[..up_to_next]);
        rest = &rest[up_to_next..];
    }

    if !found_tag {
        return (body.to_string(), Vec::new());
    }

    if let Some(ts_last) = current_ts {
        let seg = strip_redundant_tag_space(rest, raw_segments.is_empty(), clean.ends_with(char::is_whitespace));
        clean.push_str(seg);
        if !seg.is_empty() {
            raw_segments.push((ts_last, seg.to_string()));
        }
    }

    let clean_trimmed = clean.trim().to_string();
    let mut words = Vec::with_capacity(raw_segments.len());
    for i in 0..raw_segments.len() {
        let (start_ms, ref text) = raw_segments[i];
        let end_ms = raw_segments
            .get(i + 1)
            .map(|(next_ts, _)| (*next_ts).max(start_ms.saturating_add(1)))
            .unwrap_or_else(|| start_ms.saturating_add(LAST_WORD_FALLBACK_MS));
        words.push(LyricWord {
            start_ms,
            end_ms,
            text: text.clone(),
        });
    }

    (clean_trimmed, words)
}

fn strip_redundant_tag_space(s: &str, is_first: bool, prev_ends_with_space: bool) -> &str {
    if is_first || prev_ends_with_space {
        s.strip_prefix(' ').unwrap_or(s)
    } else {
        s
    }
}

fn extract_leading_timestamps(line: &str) -> (Vec<u64>, &str) {
    let mut timestamps = Vec::new();
    let mut rest = line;
    while rest.starts_with('[') {
        if let Some(close_idx) = rest.find(']') {
            let tag = &rest[1..close_idx];
            if let Some(ms) = parse_timestamp(tag) {
                timestamps.push(ms);
                rest = rest[close_idx + 1..].trim_start();
                continue;
            }
        }
        break;
    }
    (timestamps, rest)
}

/// Parse `mm:ss.xx`, `mm:ss.xxx`, `mm:ss`, or `mm:ss:xx` into milliseconds.
pub fn parse_timestamp(tag: &str) -> Option<u64> {
    let tag = tag.trim();
    let (min_str, sec_part) = tag.split_once(':')?;
    let minutes: u64 = min_str.parse().ok()?;
    let (secs, ms) = if let Some((s, frac)) = sec_part.split_once('.') {
        (s.parse::<u64>().ok()?, parse_frac_ms(frac)?)
    } else if let Some((s, frac)) = sec_part.split_once(':') {
        (s.parse::<u64>().ok()?, parse_frac_ms(frac)?)
    } else {
        (sec_part.parse::<u64>().ok()?, 0)
    };
    Some(minutes * 60_000 + secs * 1_000 + ms)
}

fn parse_frac_ms(frac: &str) -> Option<u64> {
    match frac.len() {
        1 => frac.parse::<u64>().ok().map(|v| v * 100),
        2 => frac.parse::<u64>().ok().map(|v| v * 10),
        3 => frac.parse::<u64>().ok(),
        _ => None,
    }
}

fn parse_offset_tag(line: &str) -> Option<i64> {
    if !line.starts_with('[') || !line.ends_with(']') {
        return None;
    }
    let inner = &line[1..line.len() - 1];
    let (key, val) = inner.split_once(':')?;
    if key.trim().eq_ignore_ascii_case("offset") {
        val.trim().parse::<i64>().ok()
    } else {
        None
    }
}

fn is_metadata_tag(line: &str) -> bool {
    if !line.starts_with('[') || !line.ends_with(']') {
        return false;
    }
    let inner = &line[1..line.len() - 1];
    if let Some((tag, _)) = inner.split_once(':') {
        let t = tag.trim().to_ascii_lowercase();
        return matches!(
            t.as_str(),
            "ti" | "ar" | "al" | "au" | "by" | "re" | "ve" | "length"
        );
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_and_estimates_word_timings() {
        let raw = "\
[ti:Midnight City]
[offset:250]
[00:10.00] Waiting in a car
[00:13.00] Waiting for a ride in the dark
";
        let synced = parse_lyrics(raw, LyricsSource::LocalLrc);
        assert!(synced.is_synced);
        assert!(!synced.has_word_sync);
        assert_eq!(synced.default_offset_ms, 250);
        assert_eq!(synced.lines.len(), 2);
        assert_eq!(synced.lines[0].start_ms, 10_000);
        assert_eq!(synced.lines[0].end_ms, Some(13_000));
        assert_eq!(synced.lines[0].words.len(), 4);
        assert_eq!(synced.lines[0].words.first().unwrap().start_ms, 10_000);
        assert_eq!(synced.lines[0].words.last().unwrap().end_ms, 13_000);
        let reconstructed: String = synced.lines[0]
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect();
        assert_eq!(reconstructed, "Waiting in a car");
    }

    #[test]
    fn parses_elrc_word_timestamps() {
        let raw = "[01:12.40] <01:12.40> Runnin' <01:12.75> in <01:12.90> circles,\n[01:15.00] Next line";
        let synced = parse_lyrics(raw, LyricsSource::LocalElrc);
        assert!(synced.has_word_sync);
        assert_eq!(synced.lines[0].text, "Runnin' in circles,");
        assert_eq!(synced.lines[0].words.len(), 3);
        assert_eq!(synced.lines[0].words[0].start_ms, 72_400);
        assert_eq!(synced.lines[0].words[0].end_ms, 72_750);
        assert_eq!(synced.lines[0].words[0].text, "Runnin' ");
        assert_eq!(synced.lines[0].words[1].start_ms, 72_750);
        assert_eq!(synced.lines[0].words[1].end_ms, 72_900);
        assert_eq!(synced.lines[0].words[2].start_ms, 72_900);
    }

    #[test]
    fn parses_multi_timestamp_and_sorts_chronologically() {
        let raw = "[00:40.00][01:55.00] Chorus line\n[00:15.500] Intro line";
        let synced = parse_lyrics(raw, LyricsSource::Lrclib);
        assert_eq!(synced.lines.len(), 3);
        assert_eq!(synced.lines[0].start_ms, 15_500);
        assert_eq!(synced.lines[1].start_ms, 40_000);
        assert_eq!(synced.lines[2].start_ms, 115_000);
    }

    #[test]
    fn punctuation_gives_longer_word_weight() {
        let line = LyricLine {
            start_ms: 0,
            end_ms: Some(10_000),
            text: "wait. go".to_string(),
            words: Vec::new(),
        };
        let words = estimate_word_timings(&line, Some(10_000));
        assert_eq!(words.len(), 2);
        let dur0 = words[0].end_ms - words[0].start_ms;
        let dur1 = words[1].end_ms - words[1].start_ms;
        assert!(dur0 > dur1, "expected punctuated word longer: {} vs {}", dur0, dur1);
    }

    #[test]
    fn clamps_effective_time_and_detects_instrumental_gap() {
        assert_eq!(effective_time_ms(100, -500, 0, 0), 0);
        assert_eq!(effective_time_ms(100, 0, -500, 0), 0);
        // Global +300, track -150, file +100 => net +250
        assert_eq!(effective_time_ms(1_000, 300, -150, 100), 1_250);
        // Negative offset delays lyrics (effective timestamp earlier)
        assert_eq!(effective_time_ms(1_000, -200, -100, 50), 750);

        let raw = "[00:10.00] Short line\n[00:30.00] After solo";
        let synced = parse_lyrics(raw, LyricsSource::LocalLrc);
        assert_eq!(synced.active_index(5_000), None);
        assert_eq!(synced.active_index(10_500), Some(0));
        assert_eq!(synced.active_index(30_000), Some(1));

        // Intro gap (> 5s before line 0)
        assert!(synced.instrumental_gap(3_000).is_some());
        // Instrumental solo gap between line 0 natural end and line 1
        let line_end = synced.lines[0].end_ms.unwrap();
        assert!(line_end < 20_000);
        assert!(synced.instrumental_gap(20_000).is_some());
        // No gap while line 0 is actively being sung
        assert!(synced.instrumental_gap(10_500).is_none());
    }

    #[test]
    fn splits_cjk_lines_into_smooth_chunks() {
        let raw = "[00:01.00] 東京の夜空\n[00:05.00] End";
        let synced = parse_lyrics(raw, LyricsSource::LocalLrc);
        assert!(synced.lines[0].words.len() >= 2);
        let joined: String = synced.lines[0].words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(joined, "東京の夜空");
    }

    #[test]
    fn falls_back_to_unsynced_plain_lyrics() {
        let raw = "Line one\n\nLine two";
        let synced = parse_lyrics(raw, LyricsSource::Lrclib);
        assert!(!synced.is_synced);
        assert!(!synced.has_word_sync);
        assert_eq!(synced.lines.len(), 2);
        assert_eq!(synced.active_index(1_000), None);
    }

    #[test]
    fn converts_legacy_lyrics_and_estimates_words() {
        let legacy = crate::lyrics::Lyrics {
            lines: vec![
                crate::lyrics::LyricLine { timestamp_ms: 1_000, text: "First sung line".into() },
                crate::lyrics::LyricLine { timestamp_ms: 5_000, text: "".into() },
                crate::lyrics::LyricLine { timestamp_ms: 25_000, text: "After break".into() },
            ],
            is_synced: true,
            source: "LRCLIB".into(),
        };
        let synced = SyncedLyrics::from_legacy(&legacy);
        assert!(synced.is_synced);
        assert_eq!(synced.lines.len(), 3);
        assert_eq!(synced.lines[0].words.len(), 3);
        assert!(synced.instrumental_gap(10_000).is_some());
    }
}
