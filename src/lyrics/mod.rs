pub mod lrc;
pub mod lrclib;
pub mod parser;

pub use lrc::{LyricLine, Lyrics};
pub use lrclib::{
    fetch_online, fetch_online_cascade, fetch_online_with_fallback, sanitize_query, save_to_cache,
    search_lrclib_candidates_manual, search_lrclib_manual, AutoLookupResult, LrclibCandidate,
    LrclibRecord,
};
pub use parser::{
    effective_time_ms, estimate_word_timings, parse_lyrics, InstrumentalGap, LyricWord,
    LyricsSource, SyncedLyrics,
};
