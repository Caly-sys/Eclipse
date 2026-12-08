use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

pub const GITHUB_REPO_URL: &str = "https://github.com/Caly-sys/Eclipse";
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Caly-sys/Eclipse/releases/latest";
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/Caly-sys/Eclipse/releases/latest";
pub const STANDALONE_ASSET_NAME: &str = "Eclipse-windows-x86_64-standalone.exe";
pub const CHECKSUM_ASSET_NAME: &str = "SHA256SUMS.txt";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    Velopack,
    Standalone,
}

impl InstallMode {
    pub fn label(&self) -> &'static str {
        match self {
            InstallMode::Velopack => "Installed",
            InstallMode::Standalone => "Standalone",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    UpdateAvailable {
        version: String,
        notes: String,
        mode: InstallMode,
        size_bytes: Option<u64>,
        can_self_replace: bool,
        release_url: String,
    },
    Downloading {
        version: String,
        progress_pct: u8,
    },
    Verifying {
        version: String,
    },
    ReadyToRestart {
        version: String,
        mode: InstallMode,
    },
    Error(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedStandaloneAssets {
    pub download_url: String,
    pub size_bytes: u64,
    pub sha256_digest: Option<String>,
    pub checksum_url: Option<String>,
}

/// Parses a release tag (e.g., `"v1.2.8"` or `"1.2.8"`), returning `None` for invalid or prerelease versions.
pub fn parse_release_version(tag: &str) -> Option<semver::Version> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let parsed = semver::Version::parse(trimmed).ok()?;
    if !parsed.pre.is_empty() {
        return None;
    }
    Some(parsed)
}

/// Returns `true` when `remote_tag` represents a strictly newer stable version than `current`.
pub fn is_newer_version(current: &str, remote_tag: &str) -> bool {
    let Ok(cur) = semver::Version::parse(current.trim().trim_start_matches(['v', 'V'])) else {
        return false;
    };
    let Some(remote) = parse_release_version(remote_tag) else {
        return false;
    };
    remote > cur
}

fn parse_sha256_hex(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix("sha256:").unwrap_or(raw.trim());
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// Selects ONLY `Eclipse-windows-x86_64-standalone.exe` and optional `SHA256SUMS.txt` from a GitHub Release.
pub fn select_standalone_assets(release: &GitHubRelease) -> Result<MatchedStandaloneAssets, String> {
    if release.draft || release.prerelease {
        return Err("Draft and prerelease builds are ignored".to_string());
    }

    let standalone = release
        .assets
        .iter()
        .find(|a| a.name == STANDALONE_ASSET_NAME)
        .ok_or_else(|| {
            format!("Release {} does not contain {STANDALONE_ASSET_NAME}", release.tag_name)
        })?;

    let sha256_digest = standalone.digest.as_deref().and_then(parse_sha256_hex);

    let checksum_url = release
        .assets
        .iter()
        .find(|a| a.name == CHECKSUM_ASSET_NAME)
        .map(|a| a.browser_download_url.clone());

    Ok(MatchedStandaloneAssets {
        download_url: standalone.browser_download_url.clone(),
        size_bytes: standalone.size,
        sha256_digest,
        checksum_url,
    })
}

/// Parses a `SHA256SUMS.txt` manifest and returns the 64-char lowercase hex digest for `target_filename`.
pub fn parse_sha256sums(manifest: &str, target_filename: &str) -> Option<String> {
    for raw_line in manifest.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash_part = parts.next()?.trim();
        let file_part = parts.next()?.trim();
        let Some(hex) = parse_sha256_hex(hash_part) else {
            continue;
        };
        let cleaned = file_part.trim_start_matches('*').trim();
        let basename = cleaned.rsplit(['/', '\\']).next().unwrap_or(cleaned);
        if cleaned.eq_ignore_ascii_case(target_filename)
            || basename.eq_ignore_ascii_case(target_filename)
        {
            return Some(hex);
        }
    }
    None
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), String> {
    let Some(expected) = parse_sha256_hex(expected_hex) else {
        return Err("Invalid expected SHA-256 digest".to_string());
    };
    let actual = sha256_file(path).map_err(|e| format!("Failed to hash downloaded file: {e}"))?;
    if actual != expected {
        return Err(format!(
            "SHA-256 verification failed (expected {expected}, got {actual})"
        ));
    }
    Ok(())
}

pub fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".eclipse-write-probe-{}", std::process::id()));
    match File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Debug, Clone)]
struct PendingStandalone {
    version: String,
    notes: String,
    download_url: String,
    size_bytes: u64,
    sha256_digest: Option<String>,
    checksum_url: Option<String>,
    can_self_replace: bool,
    release_url: String,
}

enum UpdaterEvent {
    UpToDate,
    #[cfg(windows)]
    VelopackAvailable {
        info: Box<velopack::UpdateInfo>,
        version: String,
        notes: String,
        size_bytes: Option<u64>,
    },
    StandaloneAvailable(PendingStandalone),
    Progress {
        version: String,
        progress_pct: u8,
    },
    Verifying {
        version: String,
    },
    ReadyToRestart {
        version: String,
        mode: InstallMode,
        staged_exe: Option<PathBuf>,
    },
    Error(String),
}

pub struct UpdaterController {
    pub mode: InstallMode,
    pub state: UpdateState,
    pub show_modal: bool,
    pub modal_opened_frame: Option<u64>,
    silent_check: bool,
    #[cfg(windows)]
    velopack_manager: Option<velopack::UpdateManager>,
    #[cfg(windows)]
    velopack_update: Option<Box<velopack::UpdateInfo>>,
    standalone_pending: Option<PendingStandalone>,
    staged_standalone_path: Option<PathBuf>,
    event_tx: Sender<UpdaterEvent>,
    event_rx: Receiver<UpdaterEvent>,
}

impl Default for UpdaterController {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdaterController {
    pub fn new() -> Self {
        let (event_tx, event_rx) = channel();

        #[cfg(windows)]
        let velopack_manager = {
            let source = velopack::sources::GithubSource::new(GITHUB_REPO_URL, None, false);
            velopack::UpdateManager::new(source, None, None).ok()
        };

        #[cfg(windows)]
        let mode = if velopack_manager.is_some() {
            InstallMode::Velopack
        } else {
            InstallMode::Standalone
        };

        #[cfg(not(windows))]
        let mode = InstallMode::Standalone;

        Self {
            mode,
            state: UpdateState::Idle,
            show_modal: false,
            modal_opened_frame: None,
            silent_check: false,
            #[cfg(windows)]
            velopack_manager,
            #[cfg(windows)]
            velopack_update: None,
            standalone_pending: None,
            staged_standalone_path: None,
            event_tx,
            event_rx,
        }
    }

    /// Lightweight constructor for tests; avoids initializing Velopack or touching disk.
    pub fn new_for_test() -> Self {
        let (event_tx, event_rx) = channel();
        Self {
            mode: InstallMode::Standalone,
            state: UpdateState::Idle,
            show_modal: false,
            modal_opened_frame: None,
            silent_check: false,
            #[cfg(windows)]
            velopack_manager: None,
            #[cfg(windows)]
            velopack_update: None,
            standalone_pending: None,
            staged_standalone_path: None,
            event_tx,
            event_rx,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Verifying { .. }
        )
    }

    pub fn badge_label(&self) -> Option<String> {
        match &self.state {
            UpdateState::UpdateAvailable { version, .. } => Some(format!("Update v{version}")),
            UpdateState::Downloading { progress_pct, .. } => {
                Some(format!("Downloading {progress_pct}%"))
            }
            UpdateState::Verifying { .. } => Some("Verifying update".to_string()),
            UpdateState::ReadyToRestart { .. } => Some("Restart to update".to_string()),
            _ => None,
        }
    }

    pub fn check_for_updates(&mut self, ctx: Option<egui::Context>, silent: bool) {
        if self.is_busy() {
            return;
        }
        self.silent_check = silent;
        self.state = UpdateState::Checking;
        self.standalone_pending = None;
        #[cfg(windows)]
        {
            self.velopack_update = None;
        }

        let tx = self.event_tx.clone();

        #[cfg(windows)]
        if self.mode == InstallMode::Velopack {
            if let Some(um) = self.velopack_manager.clone() {
                thread::spawn(move || {
                    let event = match um.check_for_updates() {
                        Ok(velopack::UpdateCheck::UpdateAvailable(info)) => {
                            let version = info.TargetFullRelease.Version.clone();
                            let notes = info.TargetFullRelease.NotesMarkdown.clone();
                            let size_bytes = if info.BaseRelease.is_some() && !info.DeltasToTarget.is_empty() {
                                Some(info.DeltasToTarget.iter().map(|d| d.Size).sum())
                            } else if info.TargetFullRelease.Size > 0 {
                                Some(info.TargetFullRelease.Size)
                            } else {
                                None
                            };
                            UpdaterEvent::VelopackAvailable {
                                info,
                                version,
                                notes,
                                size_bytes,
                            }
                        }
                        Ok(velopack::UpdateCheck::NoUpdateAvailable | velopack::UpdateCheck::RemoteIsEmpty) => {
                            UpdaterEvent::UpToDate
                        }
                        Err(e) => UpdaterEvent::Error(format!("Update check failed: {e}")),
                    };
                    let _ = tx.send(event);
                    if let Some(c) = ctx {
                        c.request_repaint();
                    }
                });
                return;
            }
        }

        thread::spawn(move || {
            let event = match check_standalone_release() {
                Ok(Some(pending)) => UpdaterEvent::StandaloneAvailable(pending),
                Ok(None) => UpdaterEvent::UpToDate,
                Err(e) => UpdaterEvent::Error(e),
            };
            let _ = tx.send(event);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn start_download(&mut self, ctx: Option<egui::Context>) {
        if self.is_busy() {
            return;
        }

        #[cfg(windows)]
        if self.mode == InstallMode::Velopack {
            let (Some(um), Some(info)) = (self.velopack_manager.clone(), self.velopack_update.clone()) else {
                self.state = UpdateState::Error("No pending Velopack update found".to_string());
                return;
            };
            let version = info.TargetFullRelease.Version.clone();
            self.silent_check = false;
            self.state = UpdateState::Downloading {
                version: version.clone(),
                progress_pct: 0,
            };

            let tx = self.event_tx.clone();
            let (prog_tx, prog_rx) = channel::<i16>();

            let relay_tx = tx.clone();
            let relay_version = version.clone();
            let relay_ctx = ctx.clone();
            thread::spawn(move || {
                let mut last_pct: u8 = 0;
                while let Ok(pct) = prog_rx.recv() {
                    let clamped = pct.clamp(0, 100) as u8;
                    if clamped != last_pct {
                        last_pct = clamped;
                        let _ = relay_tx.send(UpdaterEvent::Progress {
                            version: relay_version.clone(),
                            progress_pct: clamped,
                        });
                        if let Some(ref c) = relay_ctx {
                            c.request_repaint();
                        }
                    }
                }
            });

            thread::spawn(move || {
                let event = match um.download_updates(&info, Some(prog_tx)) {
                    Ok(()) => UpdaterEvent::ReadyToRestart {
                        version,
                        mode: InstallMode::Velopack,
                        staged_exe: None,
                    },
                    Err(e) => UpdaterEvent::Error(format!("Failed to download update: {e}")),
                };
                let _ = tx.send(event);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
            return;
        }

        let Some(mut pending) = self.standalone_pending.clone() else {
            self.state = UpdateState::Error("No pending standalone update found".to_string());
            return;
        };

        let exe_dir = match std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            Some(dir) => dir,
            None => {
                self.state = UpdateState::Error("Could not locate executable directory".to_string());
                return;
            }
        };

        if !is_dir_writable(&exe_dir) {
            pending.can_self_replace = false;
            self.standalone_pending = Some(pending.clone());
            self.state = UpdateState::UpdateAvailable {
                version: pending.version,
                notes: pending.notes,
                mode: InstallMode::Standalone,
                size_bytes: Some(pending.size_bytes),
                can_self_replace: false,
                release_url: pending.release_url,
            };
            return;
        }

        self.silent_check = false;
        let version = pending.version.clone();
        self.state = UpdateState::Downloading {
            version: version.clone(),
            progress_pct: 0,
        };
        let tx = self.event_tx.clone();

        thread::spawn(move || {
            let event = match download_and_verify_standalone(&pending, &exe_dir, &tx, ctx.as_ref()) {
                Ok(tmp_path) => UpdaterEvent::ReadyToRestart {
                    version,
                    mode: InstallMode::Standalone,
                    staged_exe: Some(tmp_path),
                },
                Err(e) => UpdaterEvent::Error(e),
            };
            let _ = tx.send(event);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn poll(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                UpdaterEvent::UpToDate => {
                    self.state = UpdateState::UpToDate;
                }
                #[cfg(windows)]
                UpdaterEvent::VelopackAvailable {
                    info,
                    version,
                    notes,
                    size_bytes,
                } => {
                    self.velopack_update = Some(info);
                    self.state = UpdateState::UpdateAvailable {
                        version,
                        notes,
                        mode: InstallMode::Velopack,
                        size_bytes,
                        can_self_replace: true,
                        release_url: GITHUB_RELEASES_PAGE.to_string(),
                    };
                }
                UpdaterEvent::StandaloneAvailable(pending) => {
                    self.state = UpdateState::UpdateAvailable {
                        version: pending.version.clone(),
                        notes: pending.notes.clone(),
                        mode: InstallMode::Standalone,
                        size_bytes: Some(pending.size_bytes),
                        can_self_replace: pending.can_self_replace,
                        release_url: pending.release_url.clone(),
                    };
                    self.standalone_pending = Some(pending);
                }
                UpdaterEvent::Progress {
                    version,
                    progress_pct,
                } => {
                    self.state = UpdateState::Downloading {
                        version,
                        progress_pct,
                    };
                }
                UpdaterEvent::Verifying { version } => {
                    self.state = UpdateState::Verifying { version };
                }
                UpdaterEvent::ReadyToRestart {
                    version,
                    mode,
                    staged_exe,
                } => {
                    self.staged_standalone_path = staged_exe;
                    self.state = UpdateState::ReadyToRestart { version, mode };
                }
                UpdaterEvent::Error(err) => {
                    if self.silent_check {
                        self.state = UpdateState::Idle;
                    } else {
                        self.state = UpdateState::Error(err);
                    }
                }
            }
        }
    }

    /// Applies a staged update and launches the updated binary. Caller must stop audio and flush DB first.
    pub fn apply_and_restart(&mut self) -> Result<(), String> {
        #[cfg(windows)]
        if self.mode == InstallMode::Velopack {
            let um = self
                .velopack_manager
                .as_ref()
                .ok_or_else(|| "Velopack manager is not initialized".to_string())?;
            let info = self
                .velopack_update
                .as_ref()
                .ok_or_else(|| "No downloaded Velopack update available".to_string())?;
            um.wait_exit_then_apply_updates(&**info, false, true, Vec::<String>::new())
                .map_err(|e| format!("Failed to apply Velopack update: {e}"))?;
            return Ok(());
        }

        let tmp_path = self
            .staged_standalone_path
            .as_ref()
            .ok_or_else(|| "No verified standalone update file staged".to_string())?
            .clone();

        self_replace::self_replace(&tmp_path)
            .map_err(|e| format!("Failed to replace executable: {e}"))?;
        self.staged_standalone_path = None;
        let _ = fs::remove_file(&tmp_path);

        let exe = std::env::current_exe()
            .map_err(|e| format!("Updated, but failed to locate executable to relaunch: {e}"))?;
        std::process::Command::new(exe)
            .arg("--restarted")
            .spawn()
            .map_err(|e| format!("Updated, but failed to relaunch Eclipse: {e}"))?;

        Ok(())
    }

    pub fn open_release_page(&self) {
        let url = match &self.state {
            UpdateState::UpdateAvailable { release_url, .. } => release_url.as_str(),
            _ => GITHUB_RELEASES_PAGE,
        };
        let _ = webbrowser::open(url);
    }
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn check_standalone_release() -> Result<Option<PendingStandalone>, String> {
    let user_agent = format!("Eclipse/{CURRENT_VERSION}");
    let resp = http_agent()
        .get(GITHUB_LATEST_RELEASE_API)
        .set("User-Agent", &user_agent)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Failed to reach GitHub Releases: {e}"))?;

    let release: GitHubRelease = resp
        .into_json()
        .map_err(|e| format!("Failed to parse GitHub Release JSON: {e}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Ok(None);
    }

    let Some(parsed_ver) = parse_release_version(&release.tag_name) else {
        return Ok(None);
    };

    let matched = select_standalone_assets(&release)?;
    let can_self_replace = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(is_dir_writable))
        .unwrap_or(false);

    Ok(Some(PendingStandalone {
        version: parsed_ver.to_string(),
        notes: release.body.unwrap_or_default(),
        download_url: matched.download_url,
        size_bytes: matched.size_bytes,
        sha256_digest: matched.sha256_digest,
        checksum_url: matched.checksum_url,
        can_self_replace,
        release_url: release
            .html_url
            .unwrap_or_else(|| GITHUB_RELEASES_PAGE.to_string()),
    }))
}

fn download_and_verify_standalone(
    pending: &PendingStandalone,
    exe_dir: &Path,
    tx: &Sender<UpdaterEvent>,
    ctx: Option<&egui::Context>,
) -> Result<PathBuf, String> {
    let agent = http_agent();
    let user_agent = format!("Eclipse/{CURRENT_VERSION}");

    let expected_sha256 = if let Some(ref digest) = pending.sha256_digest {
        digest.clone()
    } else if let Some(ref checksum_url) = pending.checksum_url {
        let body = agent
            .get(checksum_url)
            .set("User-Agent", &user_agent)
            .call()
            .map_err(|e| format!("Failed to download {CHECKSUM_ASSET_NAME}: {e}"))?
            .into_string()
            .map_err(|e| format!("Failed to read {CHECKSUM_ASSET_NAME}: {e}"))?;
        parse_sha256sums(&body, STANDALONE_ASSET_NAME).ok_or_else(|| {
            format!("Checksum for {STANDALONE_ASSET_NAME} not found in {CHECKSUM_ASSET_NAME}")
        })?
    } else {
        return Err("Release does not include a SHA-256 checksum; update aborted".to_string());
    };

    let resp = agent
        .get(&pending.download_url)
        .set("User-Agent", &user_agent)
        .call()
        .map_err(|e| format!("Failed to download update: {e}"))?;

    let content_len = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(pending.size_bytes);

    let tmp_path = exe_dir.join(format!(".eclipse-update-{}.exe.tmp", std::process::id()));
    let download_result = (|| -> Result<(), String> {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("Failed to create temporary update file: {e}"))?;
        let mut writer = BufWriter::new(file);
        let mut reader = resp.into_reader();
        let mut buf = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 0;

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Download interrupted: {e}"))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("Failed writing update file: {e}"))?;
            downloaded += n as u64;
            if let Some(pct) = downloaded.saturating_mul(100).checked_div(content_len) {
                let pct = pct.min(100) as u8;
                if pct != last_pct {
                    last_pct = pct;
                    let _ = tx.send(UpdaterEvent::Progress {
                        version: pending.version.clone(),
                        progress_pct: pct,
                    });
                    if let Some(c) = ctx {
                        c.request_repaint();
                    }
                }
            }
        }
        writer
            .flush()
            .map_err(|e| format!("Failed flushing update file: {e}"))?;
        Ok(())
    })();

    if let Err(err) = download_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    let _ = tx.send(UpdaterEvent::Verifying {
        version: pending.version.clone(),
    });
    if let Some(c) = ctx {
        c.request_repaint();
    }

    if let Err(err) = verify_sha256_file(&tmp_path, &expected_sha256) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(tmp_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TestTempDir;

    #[test]
    fn test_semver_comparison_and_prereleases() {
        assert!(is_newer_version("1.2.6", "v1.2.7"));
        assert!(is_newer_version("1.2.6", "1.2.7"));
        assert!(!is_newer_version("1.2.7", "v1.2.7"));
        assert!(!is_newer_version("1.2.7", "v1.2.6"));
        assert!(!is_newer_version("1.2.7", "v1.2.8-rc.1"));
        assert!(!is_newer_version("1.2.7", "v2.0.0-alpha.1"));
        assert!(!is_newer_version("1.2.7", "not-a-version"));
    }

    #[test]
    fn test_select_standalone_assets_ignores_setup_and_nupkg() {
        let json = r#"{
            "tag_name": "v1.2.8",
            "body": "Bug fixes and improvements.",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Caly-sys/Eclipse/releases/tag/v1.2.8",
            "assets": [
                {
                    "name": "Eclipse-win-Setup.exe",
                    "browser_download_url": "https://example.invalid/Eclipse-win-Setup.exe",
                    "size": 12000000
                },
                {
                    "name": "releases.win.json",
                    "browser_download_url": "https://example.invalid/releases.win.json",
                    "size": 1024
                },
                {
                    "name": "Eclipse-1.2.8-full.nupkg",
                    "browser_download_url": "https://example.invalid/Eclipse-1.2.8-full.nupkg",
                    "size": 11500000
                },
                {
                    "name": "Eclipse-1.2.8-delta.nupkg",
                    "browser_download_url": "https://example.invalid/Eclipse-1.2.8-delta.nupkg",
                    "size": 500000
                },
                {
                    "name": "Eclipse-windows-x86_64-standalone.exe",
                    "browser_download_url": "https://example.invalid/Eclipse-windows-x86_64-standalone.exe",
                    "size": 11000000,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://example.invalid/SHA256SUMS.txt",
                    "size": 128
                }
            ]
        }"#;

        let release: GitHubRelease = serde_json::from_str(json).expect("parse release JSON");
        let matched = select_standalone_assets(&release).expect("match standalone asset");
        assert_eq!(
            matched.download_url,
            "https://example.invalid/Eclipse-windows-x86_64-standalone.exe"
        );
        assert_eq!(matched.size_bytes, 11000000);
        assert_eq!(
            matched.sha256_digest.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            matched.checksum_url.as_deref(),
            Some("https://example.invalid/SHA256SUMS.txt")
        );
    }

    #[test]
    fn test_select_standalone_assets_rejects_setup_only_and_prerelease() {
        let setup_only = GitHubRelease {
            tag_name: "v1.2.8".to_string(),
            name: None,
            body: None,
            draft: false,
            prerelease: false,
            html_url: None,
            assets: vec![GitHubAsset {
                name: "Eclipse-win-Setup.exe".to_string(),
                browser_download_url: "https://example.invalid/Eclipse-win-Setup.exe".to_string(),
                size: 12000000,
                digest: None,
            }],
        };
        assert!(select_standalone_assets(&setup_only).is_err());

        let prerelease = GitHubRelease {
            tag_name: "v1.2.8".to_string(),
            name: None,
            body: None,
            draft: false,
            prerelease: true,
            html_url: None,
            assets: vec![GitHubAsset {
                name: STANDALONE_ASSET_NAME.to_string(),
                browser_download_url: "https://example.invalid/standalone.exe".to_string(),
                size: 11000000,
                digest: None,
            }],
        };
        assert!(select_standalone_assets(&prerelease).is_err());
    }

    #[test]
    fn test_parse_sha256sums_formats() {
        let manifest = "\
            # Release checksums\n\
            aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  Eclipse-win-Setup.exe\n\
            ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789 *./dist/Eclipse-windows-x86_64-standalone.exe\n\
            not_hex_at_all  Eclipse-windows-x86_64-standalone.exe\n";

        assert_eq!(
            parse_sha256sums(manifest, STANDALONE_ASSET_NAME).as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789")
        );
        assert_eq!(parse_sha256sums(manifest, "missing.exe"), None);
        assert_eq!(
            parse_sha256sums("short  Eclipse-windows-x86_64-standalone.exe", STANDALONE_ASSET_NAME),
            None
        );
    }

    #[test]
    fn test_verify_sha256_file_pass_and_mismatch() {
        let dir = TestTempDir::new("updater_sha256");
        let file_path = dir.path().join("payload.bin");
        fs::write(&file_path, b"eclipse-updater-payload").expect("write payload");

        let actual = sha256_file(&file_path).expect("hash payload");
        assert!(verify_sha256_file(&file_path, &actual.to_ascii_uppercase()).is_ok());

        let wrong = "0".repeat(64);
        assert!(verify_sha256_file(&file_path, &wrong).is_err());
        assert!(is_dir_writable(dir.path()));
    }
}
