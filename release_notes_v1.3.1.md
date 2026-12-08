## Eclipse v1.3.1

### Audio Engine & DSP
- **WASAPI Exclusive & Live Device Switching**: Added Windows WASAPI Exclusive (`wasapi`) negotiation with clean fallback notices, fixed toggle snap-back and false disconnect pauses, and enabled live output device switching without pausing playback.
- **Gapless, Crossfade, Speed & Trim**: Added sample-accurate deck pre-queueing for gapless playback, equal-power crossfades, variable speed (`0.5x`-`2.0x`) with WSOLA pitch lock, A-B looping, and non-destructive per-track intro/outro trim.

### CLI Mode Upgrade
- **Auto-Fullscreen & Tab Autocomplete**: Entering CLI Mode transitions cleanly into fullscreen and restores on exit; added real-time `Tab`/`Shift+Tab` autocomplete with CJK/space auto-quoting, inline ghost preview, and draft-preserving `Up`/`Down` history.
- **Stateful Numbered Targeting & Expanded Commands**: Run `play <N>`, `pick <N>`, or `q next <N>` against numbered `find`, `/<query>`, `albums`, `artists`, `pl`, `favs`, and `device` outputs, alongside `random [N]`, relative/absolute `seek`, `device`, `exclusive`, `crossfade`, `trim`, `info`, `lyrics refetch`, `romaji`, `dim`, `overlay`, and grouped `help`.

### Library & UI Polish
- **Albums & Artists Overhaul**: Excluded playlist dumps from creating fake albums, added `128x128` row and `384x384` card thumbnail cache tiers, split/deduplicated multi-artist collaborations cleanly, and switched artist cards strictly to verified artist profile portraits.
- **Embedded About Changelog & UI Fixes**: Added an offline Overview / Changelog view directly in the About screen, removed the CLI bottom command bar gap, and fixed Downloads popup clipping.
