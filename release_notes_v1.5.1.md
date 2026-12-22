## Eclipse v1.5.1

Windows stability and hang-prevention patch release.

### Fixes
- **Win32 Tray Deadlock & Hidden-Window Repaint Spin**: Eliminated cross-thread `TrackPopupMenuEx` / synchronous `ShowWindow` calls from background threads by dispatching tray menu and restore events to the main UI thread (with non-blocking `ShowWindowAsync` wake), and skipped UI panel layout/rendering while hidden in the system tray to stop hidden-window OpenGL/CPU spin.
- **Single-Instance Lock & Tray Restore**: Added an atomic Windows named mutex, pre-bound local IPC wake listener, and hidden-window restore pass so launching Eclipse while minimized to tray reliably surfaces the existing window.
- **Offload Filesystem & SQLite Work**: Moved track relocation/pruning and incremental scan lookups off the UI thread, deduplicated triple-prune passes into a single batched background transaction, enabled SQLite `PRAGMA busy_timeout = 5000`, and filtered `LibraryWatcher` to debounce bursts and ignore non-audio sidecar/temp writes (`.lrc`, `.elrc`, `.tmp`, `.part`).
- **Audio Prequeue Retry Guard**: Prevented missing or unreadable upcoming tracks from repeatedly attempting synchronous decode on every UI frame during the prequeue window.
- **Bounded Shutdown, WAL Checkpointing & PiP Polish**: Bounded `StreamController::shutdown()` wait to 450ms so exit never hangs behind blocked HTTP/WebView tasks, added a best-effort SQLite WAL checkpoint on exit, and guarded PiP `InnerSize` updates and idle repaints.
