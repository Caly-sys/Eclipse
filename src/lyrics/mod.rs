pub mod lrc;
pub mod lrclib;
pub mod parser;

pub use lrc::{LyricLine, Lyrics};
pub use lrclib::{fetch_online, fetch_online_with_fallback, save_to_cache, search_lrclib_manual, LrclibRecord};
pub use parser::{
    effective_time_ms, estimate_word_timings, parse_lyrics, InstrumentalGap, LyricWord,
    LyricsSource, SyncedLyrics,
};
