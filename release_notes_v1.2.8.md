## Eclipse v1.2.8 — Dual-Mode Auto-Updater

### Auto-Updater (Installed & Standalone)
- **Installed builds (`Eclipse-win-Setup.exe`)**: Packaged with Velopack (`win-x64`) for clean installation and automatic delta `.nupkg` updates from GitHub Releases.
- **Standalone builds (`Eclipse-windows-x86_64-standalone.exe`)**: Built-in self-updater powered by `self-replace` with streaming download progress, `SHA256SUMS.txt` / GitHub digest verification, and automatic relaunch (`--restarted`).
- **Read-only location fallback**: Detects non-writable folders (such as `Program Files`) before downloading standalone updates and offers **Open Release Page** instead of failing mid-swap.
- **Clean shutdown on update**: Stops audio playback, saves settings, checkpoints the SQLite WAL database, and releases tray/file watcher handles before applying updates.

### Minimalist Update UI
- Silent background update check on startup (enabled by default; offline errors remain silent).
- Subtle titlebar update pill badge when a newer release is available, downloading, or ready to install.
- Update modal showing current -> target version, install mode (`Installed` vs `Standalone`), scrollable release notes, download progress bar, and **Install & Restart** / **Later** actions.
- Added an **Updates** section under **Settings > Appearance** with a startup-check toggle, install mode badge, live status, and **Check for Updates** button.

### Release Pipeline
- Added a unified Windows GitHub Actions release workflow (`.github/workflows/release.yml`) triggered on `v*.*.*` tags that verifies the tag against `Cargo.toml`, runs `cargo test`, builds the release binary, and publishes both Velopack (`Eclipse-win-Setup.exe`, `releases.win.json`, `.nupkg`) and standalone (`Eclipse-windows-x86_64-standalone.exe`, `SHA256SUMS.txt`) assets.
