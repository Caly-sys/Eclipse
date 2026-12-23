## Eclipse v1.5.2

Windows stability patch fixing the close-to-tray black screen, mid-track Hi-Res audio contention, and Fullscreen lyrics repaint spin.

### Fixes
- **Close-to-Tray Black Screen (`X` / `Alt+F4`)**: Captured the real Win32 `HWND` directly from `eframe` via `raw_window_handle` (eliminating ambiguous `EnumWindows` matches), deferred `SW_HIDE` until Fullscreen exits cleanly while continuing to paint, verified `IsWindowVisible(hwnd) == 0` before suppressing UI rendering, and unified real exit cleanup so closing never lingers on a black frame.
- **Real-Time Hi-Res Audio Mixer Contention**: Refactored `ContinuousMixerSource::next()` (and WASAPI Exclusive pull) to batch 128 stereo frames per `try_lock()` — cutting 96 kHz mutex traffic 128x and returning silence instead of blocking on contention — and moved `DeckTrack::prebuffer()` disk reads and file drops outside the mixer lock.
- **Fullscreen Lyrics & Repaint Stability**: Throttled and bounded missing remote artwork probes in Fullscreen so fade timers and `fs::is_file()` never loop, capped continuous playback / synced lyrics repaints to ~60 Hz (`16ms`) to keep Win32 message pumping responsive, and skipped off-screen lyric text shaping via cached line heights.
- **Stream `RwLock` Hardening**: Replaced poison-panicking `.read().unwrap()` / `.write().unwrap()` calls in YouTube/WebView stream playback with poison-safe recovery.
