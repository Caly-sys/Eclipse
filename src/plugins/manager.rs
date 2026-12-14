use crate::config::AppConfig;
use crate::library::db::Database;
use crate::library::model::Track;
use crate::plugins::discord_ipc::{DiscordIpcTransport, NativeDiscordIpc};
use crate::plugins::dsp_cabi::{compute_file_sha256, CAbiDspProcessor};
use crate::plugins::dsp_loader::{
    load_declarative_dsp_from_path, AtomicParamBank, DeclarativeDspProcessor, DeclarativeDspSpec,
    PluginDspBridge, SafeDspChain, SafeDspSlot, MAX_DSP_PARAMS,
};
use crate::plugins::host_api::{
    validate_cover_download_url, HttpRequest, HttpResponse, PluginHttpTransport, PluginLogBuffer,
    PluginLyricsResult, PluginPresenceState, PluginTrackInfo, UreqTransport,
};
use crate::plugins::manifest::{
    is_native_dsp_entry, parse_manifest, resolve_safe_entry_path, PluginKind, PluginPermissions,
    PluginSettingSchema, PluginSettingType, PluginStatus,
};
use crate::plugins::runtime::{
    run_fetch_lyrics, run_identify_track, run_playback_hook, run_presence_clear,
    run_presence_update, validate_lua_plugin_script, LuaExecutionContext,
};
use crate::plugins::theme_loader::load_plugin_theme_from_path;
use crate::plugins::visualizer_loader::{load_visualizer_shader_from_path, GlVisualizerRenderer};
use crate::ui::theme::Theme;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

pub const MAX_CONSECUTIVE_FAILURES: u32 = 3;

struct RejectAllTransport;
impl PluginHttpTransport for RejectAllTransport {
    fn send(&self, _req: &HttpRequest) -> Result<HttpResponse, String> {
        Err("Network calls are not allowed during plugin manifest loading".to_string())
    }
    fn fetch_bytes(&self, _url: &str) -> Result<Vec<u8>, String> {
        Err("Network calls are not allowed during plugin manifest loading".to_string())
    }
}

/// Returns `<eclipse_data_dir>/plugins`, creating it if missing.
pub fn plugins_dir() -> PathBuf {
    let dir = crate::config::app_data_dir().join("plugins");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Discovered plugin entry and its fault-isolated runtime status.
#[derive(Debug, Clone)]
pub struct InstalledPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: PluginKind,
    pub author: Option<String>,
    pub description: Option<String>,
    pub capabilities: Vec<String>,
    pub permissions: Option<toml::Table>,
    pub settings: Option<toml::Table>,
    pub parsed_permissions: PluginPermissions,
    pub setting_schemas: Vec<PluginSettingSchema>,
    pub config_values: HashMap<String, String>,
    pub dir: PathBuf,
    pub entry_path: Option<PathBuf>,
    pub status: PluginStatus,
    pub enabled: bool,
    pub loaded_theme: Option<Theme>,
    pub loaded_shader: Option<String>,
    pub shader_revision: u64,
    pub is_native_dsp: bool,
    pub binary_sha256: Option<String>,
    pub dsp_spec: Option<DeclarativeDspSpec>,
    pub dsp_param_bank: Option<Arc<AtomicParamBank>>,
    pub dsp_param_indices: HashMap<String, usize>,
    pub lua_script: Option<String>,
    pub consecutive_failures: u32,
    pub logs: Arc<PluginLogBuffer>,
}

/// Snapshot of an enabled Lua plugin for safe off-UI-thread execution.
#[derive(Clone)]
pub struct LuaPluginSnapshot {
    pub id: String,
    pub name: String,
    pub script: String,
    pub allowed_hosts: Vec<String>,
    pub allow_discord_rpc: bool,
    pub config_values: HashMap<String, String>,
    pub capabilities: Vec<String>,
    pub logs: Arc<PluginLogBuffer>,
}

pub type PluginLyricsHandle = Arc<RwLock<Vec<LuaPluginSnapshot>>>;

/// Runs enabled Lua lyrics plugins in order off the UI thread.
pub fn run_lyrics_plugins(
    handle: &PluginLyricsHandle,
    track: &PluginTrackInfo,
) -> Option<PluginLyricsResult> {
    let snapshots = handle.read().ok()?.clone();
    for snap in snapshots {
        let ctx = LuaExecutionContext::with_default_http(
            &snap.id,
            snap.allowed_hosts.clone(),
            snap.config_values.clone(),
            Arc::clone(&snap.logs),
        );
        match run_fetch_lyrics(&snap.script, track, &ctx) {
            Ok(Some(res)) => return Some(res),
            Ok(None) => {}
            Err(err) => {
                snap.logs.push("ERROR", err);
            }
        }
    }
    None
}

/// Result returned by [`PluginManager::poll`] each UI frame.
#[derive(Debug, Default, Clone)]
pub struct PluginPollResult {
    pub theme_updated: bool,
    pub visualizer_updated: bool,
    pub reload_completed: bool,
    pub toast_message: Option<String>,
    pub identified_track: Option<Track>,
}

enum HotReloadEvent {
    Updated { plugin_id: String, theme: Box<Theme> },
    ParseError { plugin_id: String, message: String },
    Removed { plugin_id: String },
}

enum VisualizerReloadEvent {
    Updated { plugin_id: String, shader: String },
    ReadError { plugin_id: String, message: String },
    Removed { plugin_id: String },
}

enum DspReloadEvent {
    Updated {
        plugin_id: String,
        spec: DeclarativeDspSpec,
    },
    ParseError {
        plugin_id: String,
        message: String,
    },
    Removed {
        plugin_id: String,
    },
}

fn build_dsp_param_map(schemas: &[PluginSettingSchema]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    let mut idx = 0usize;
    for s in schemas {
        if s.value_type == PluginSettingType::Number && idx < MAX_DSP_PARAMS {
            map.insert(s.key.clone(), idx);
            idx += 1;
        }
    }
    map
}

fn sync_dsp_bank_from_values(
    bank: &AtomicParamBank,
    indices: &HashMap<String, usize>,
    values: &HashMap<String, String>,
) {
    for (key, &idx) in indices {
        if let Some(val) = values.get(key).and_then(|raw| raw.trim().parse::<f32>().ok()) {
            bank.set(idx, val);
        }
    }
}

enum WorkerJob {
    PlaybackEvent {
        hook_name: &'static str,
        track: PluginTrackInfo,
        targets: Vec<LuaPluginSnapshot>,
        ctx: Option<egui::Context>,
    },
    IdentifyMetadata {
        track: Track,
        db: Database,
        targets: Vec<LuaPluginSnapshot>,
        ctx: Option<egui::Context>,
    },
    PresenceUpdate {
        state: PluginPresenceState,
        targets: Vec<LuaPluginSnapshot>,
    },
    PresenceClear {
        targets: Vec<LuaPluginSnapshot>,
        disconnect: bool,
        done_tx: Option<mpsc::Sender<()>>,
    },
}

enum WorkerOutcome {
    HookResult {
        plugin_id: String,
        err: Option<String>,
    },
    IdentifyFinished {
        result: Box<Result<Option<(Track, String)>, String>>,
    },
}

fn default_config_map(schemas: &[PluginSettingSchema]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for s in schemas {
        if let Some(ref def) = s.default {
            map.insert(s.key.clone(), def.clone());
        }
    }
    map
}

fn make_error_plugin(
    id: String,
    name: String,
    dir: PathBuf,
    err: String,
) -> InstalledPlugin {
    let logs = Arc::new(PluginLogBuffer::new());
    logs.push("ERROR", &err);
    InstalledPlugin {
        id,
        name,
        version: "0.0.0".to_string(),
        kind: PluginKind::Unknown("invalid".to_string()),
        author: None,
        description: None,
        capabilities: Vec::new(),
        permissions: None,
        settings: None,
        parsed_permissions: PluginPermissions::default(),
        setting_schemas: Vec::new(),
        config_values: HashMap::new(),
        dir,
        entry_path: None,
        status: PluginStatus::Error(err),
        enabled: false,
        loaded_theme: None,
        loaded_shader: None,
        shader_revision: 0,
        is_native_dsp: false,
        binary_sha256: None,
        dsp_spec: None,
        dsp_param_bank: None,
        dsp_param_indices: HashMap::new(),
        lua_script: None,
        consecutive_failures: 0,
        logs,
    }
}

fn is_id_disabled(disabled_ids: &[String], id: &str) -> bool {
    disabled_ids.iter().any(|d| d.eq_ignore_ascii_case(id))
}

fn folder_fallback_id(dir: &Path) -> String {
    dir.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown-plugin")
        .to_string()
}

/// Scans `<dir>/*/plugin.toml` one level deep with strict per-plugin fault isolation.
pub fn scan_plugins_dir(dir: &Path, disabled_ids: &[String]) -> Vec<InstalledPlugin> {
    let mut plugins = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return plugins;
    };

    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();

    let mut seen_ids: HashSet<String> = HashSet::new();

    for plugin_dir in subdirs {
        let manifest_path = plugin_dir.join("plugin.toml");
        if !manifest_path.is_file() {
            continue;
        }

        let fallback_id = folder_fallback_id(&plugin_dir);
        let raw_manifest = match fs::read_to_string(&manifest_path) {
            Ok(s) => s,
            Err(e) => {
                plugins.push(make_error_plugin(
                    fallback_id.clone(),
                    fallback_id,
                    plugin_dir,
                    format!("Failed to read plugin.toml: {e}"),
                ));
                continue;
            }
        };

        let manifest = match parse_manifest(&raw_manifest) {
            Ok(m) => m,
            Err(e) => {
                plugins.push(make_error_plugin(
                    fallback_id.clone(),
                    fallback_id,
                    plugin_dir,
                    e,
                ));
                continue;
            }
        };

        let id_key = manifest.id.to_ascii_lowercase();
        if !seen_ids.insert(id_key) {
            let err_msg = format!("Duplicate plugin id '{}' in another folder", manifest.id);
            let logs = Arc::new(PluginLogBuffer::new());
            logs.push("ERROR", &err_msg);
            plugins.push(InstalledPlugin {
                id: manifest.id.clone(),
                name: manifest.name,
                version: manifest.version,
                kind: manifest.kind,
                author: manifest.author,
                description: manifest.description,
                capabilities: manifest.capabilities,
                permissions: manifest.permissions,
                settings: manifest.settings,
                parsed_permissions: manifest.parsed_permissions,
                setting_schemas: manifest.setting_schemas,
                config_values: HashMap::new(),
                dir: plugin_dir,
                entry_path: None,
                status: PluginStatus::Error(err_msg),
                enabled: false,
                loaded_theme: None,
                loaded_shader: None,
                shader_revision: 0,
                is_native_dsp: false,
                binary_sha256: None,
                dsp_spec: None,
                dsp_param_bank: None,
                dsp_param_indices: HashMap::new(),
                lua_script: None,
                consecutive_failures: 0,
                logs,
            });
            continue;
        }

        let enabled = !is_id_disabled(disabled_ids, &manifest.id);
        let entry_result = resolve_safe_entry_path(&plugin_dir, &manifest.entry);
        let logs = Arc::new(PluginLogBuffer::new());
        let config_values = default_config_map(&manifest.setting_schemas);
        let is_native_dsp = manifest.kind == PluginKind::Dsp && is_native_dsp_entry(&manifest.entry);
        let mut binary_sha256: Option<String> = None;
        let mut dsp_spec: Option<DeclarativeDspSpec> = None;
        let mut dsp_param_indices = HashMap::new();
        let mut dsp_param_bank: Option<Arc<AtomicParamBank>> = None;

        let (entry_path, status, loaded_theme, loaded_shader, shader_revision, lua_script) =
            match (&manifest.kind, entry_result) {
                (PluginKind::Unknown(other), _) => (
                    None,
                    PluginStatus::Unsupported(format!("Plugin kind '{other}' is not supported yet")),
                    None,
                    None,
                    0,
                    None,
                ),
                (PluginKind::Theme, Err(err))
                | (PluginKind::Lua, Err(err))
                | (PluginKind::Visualizer, Err(err))
                | (PluginKind::Dsp, Err(err)) => {
                    logs.push("ERROR", &err);
                    (None, PluginStatus::Error(err), None, None, 0, None)
                }
                (PluginKind::Theme, Ok(path)) => {
                    if !enabled {
                        (Some(path), PluginStatus::Disabled, None, None, 0, None)
                    } else {
                        match load_plugin_theme_from_path(&path, &manifest.name) {
                            Ok(theme) => {
                                (Some(path), PluginStatus::Loaded, Some(theme), None, 0, None)
                            }
                            Err(err) => {
                                logs.push("ERROR", &err);
                                (Some(path), PluginStatus::Error(err), None, None, 0, None)
                            }
                        }
                    }
                }
                (PluginKind::Visualizer, Ok(path)) => {
                    if !enabled {
                        (Some(path), PluginStatus::Disabled, None, None, 0, None)
                    } else {
                        match load_visualizer_shader_from_path(&path) {
                            Ok(shader) => {
                                (Some(path), PluginStatus::Loaded, None, Some(shader), 1, None)
                            }
                            Err(err) => {
                                logs.push("ERROR", &err);
                                (Some(path), PluginStatus::Error(err), None, None, 0, None)
                            }
                        }
                    }
                }
                (PluginKind::Dsp, Ok(path)) => {
                    dsp_param_indices = build_dsp_param_map(&manifest.setting_schemas);
                    let bank = Arc::new(AtomicParamBank::new());
                    sync_dsp_bank_from_values(&bank, &dsp_param_indices, &config_values);
                    dsp_param_bank = Some(bank);

                    if is_native_dsp {
                        // Never load native dynamic library during scan; compute SHA-256 only
                        match compute_file_sha256(&path) {
                            Ok(sha) => {
                                binary_sha256 = Some(sha);
                                let st = if enabled {
                                    PluginStatus::Loaded
                                } else {
                                    PluginStatus::Disabled
                                };
                                (Some(path), st, None, None, 0, None)
                            }
                            Err(err) => {
                                logs.push("ERROR", &err);
                                (Some(path), PluginStatus::Error(err), None, None, 0, None)
                            }
                        }
                    } else if !enabled {
                        (Some(path), PluginStatus::Disabled, None, None, 0, None)
                    } else {
                        match load_declarative_dsp_from_path(&path) {
                            Ok(spec) => {
                                dsp_spec = Some(spec);
                                (Some(path), PluginStatus::Loaded, None, None, 0, None)
                            }
                            Err(err) => {
                                logs.push("ERROR", &err);
                                (Some(path), PluginStatus::Error(err), None, None, 0, None)
                            }
                        }
                    }
                }
                (PluginKind::Lua, Ok(path)) => match fs::read_to_string(&path) {
                    Ok(script) => {
                        if !enabled {
                            (
                                Some(path),
                                PluginStatus::Disabled,
                                None,
                                None,
                                0,
                                Some(script),
                            )
                        } else {
                            let val_ctx = LuaExecutionContext {
                                plugin_id: manifest.id.clone(),
                                allowed_hosts: Vec::new(),
                                allow_discord_rpc: false,
                                config_values: config_values.clone(),
                                transport: Arc::new(RejectAllTransport),
                                discord_ipc: None,
                                logs: Arc::clone(&logs),
                                timeout: Duration::from_secs(1),
                            };
                            match validate_lua_plugin_script(&script, &val_ctx) {
                                Ok(()) => (
                                    Some(path),
                                    PluginStatus::Loaded,
                                    None,
                                    None,
                                    0,
                                    Some(script),
                                ),
                                Err(err) => {
                                    logs.push("ERROR", &err);
                                    (
                                        Some(path),
                                        PluginStatus::Error(err),
                                        None,
                                        None,
                                        0,
                                        Some(script),
                                    )
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let err = format!("Failed to read entry '{}': {e}", path.display());
                        logs.push("ERROR", &err);
                        (Some(path), PluginStatus::Error(err), None, None, 0, None)
                    }
                },
            };

        plugins.push(InstalledPlugin {
            id: manifest.id,
            name: manifest.name,
            version: manifest.version,
            kind: manifest.kind,
            author: manifest.author,
            description: manifest.description,
            capabilities: manifest.capabilities,
            permissions: manifest.permissions,
            settings: manifest.settings,
            parsed_permissions: manifest.parsed_permissions,
            setting_schemas: manifest.setting_schemas,
            config_values,
            dir: plugin_dir,
            entry_path,
            status,
            enabled,
            loaded_theme,
            loaded_shader,
            shader_revision,
            is_native_dsp,
            binary_sha256,
            dsp_spec,
            dsp_param_bank,
            dsp_param_indices,
            lua_script,
            consecutive_failures: 0,
            logs,
        });
    }

    plugins
}

/// Checks whether `path` changed on disk since `last_stamp` and re-parses it if needed.
pub fn poll_theme_file_change(
    path: &Path,
    fallback_name: &str,
    last_stamp: &mut Option<(SystemTime, u64)>,
) -> Option<Result<Theme, String>> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            if last_stamp.is_some() {
                *last_stamp = None;
                return Some(Err(format!("Theme file unavailable: {e}")));
            }
            return None;
        }
    };

    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let stamp = (modified, meta.len());
    if *last_stamp == Some(stamp) {
        return None;
    }

    *last_stamp = Some(stamp);
    Some(load_plugin_theme_from_path(path, fallback_name))
}

/// Checks whether a visualizer shader file changed on disk since `last_stamp` and reloads it.
pub fn poll_visualizer_file_change(
    path: &Path,
    last_stamp: &mut Option<(SystemTime, u64)>,
) -> Option<Result<String, String>> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            if last_stamp.is_some() {
                *last_stamp = None;
                return Some(Err(format!("Shader file unavailable: {e}")));
            }
            return None;
        }
    };

    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let stamp = (modified, meta.len());
    if *last_stamp == Some(stamp) {
        return None;
    }

    *last_stamp = Some(stamp);
    Some(load_visualizer_shader_from_path(path))
}

pub const PRESENCE_DEBOUNCE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq)]
pub enum PresenceAction {
    None,
    EmitUpdate(PluginPresenceState),
    EmitClear,
}

/// Debounces Discord Rich Presence updates (~1 s) across seeks/skips and clears on stop.
#[derive(Debug, Default)]
pub struct PresenceTracker {
    last_emitted: Option<PluginPresenceState>,
    last_seen: Option<(String, bool, u64)>,
    pending: Option<(PluginPresenceState, Instant)>,
}

impl PresenceTracker {
    fn state_key(s: &PluginPresenceState) -> String {
        format!("{}|{}|{}|{}|{}", s.source, s.title, s.artist, s.album, s.duration_secs)
    }

    pub fn update(
        &mut self,
        now: Instant,
        current: Option<PluginPresenceState>,
    ) -> PresenceAction {
        let Some(cur) = current else {
            let had_state = self.last_emitted.is_some() || self.pending.is_some();
            self.last_emitted = None;
            self.last_seen = None;
            self.pending = None;
            return if had_state {
                PresenceAction::EmitClear
            } else {
                PresenceAction::None
            };
        };

        let key = Self::state_key(&cur);
        let trigger_change = match self.last_seen {
            None => true,
            Some((ref prev_key, prev_playing, prev_pos)) => {
                *prev_key != key
                    || prev_playing != cur.is_playing
                    || cur.position_secs.abs_diff(prev_pos) >= 3
            }
        };
        self.last_seen = Some((key, cur.is_playing, cur.position_secs));

        if trigger_change || (self.last_emitted.is_none() && self.pending.is_none()) {
            self.pending = Some((cur, now));
        } else if let Some((ref mut pending_state, _)) = self.pending {
            *pending_state = cur;
        }

        if let Some((ref pending_state, since)) = self.pending {
            if now.duration_since(since) >= PRESENCE_DEBOUNCE {
                let state = pending_state.clone();
                self.pending = None;
                self.last_emitted = Some(state.clone());
                return PresenceAction::EmitUpdate(state);
            }
        }

        PresenceAction::None
    }
}

fn request_shared_repaint(shared: &Arc<Mutex<Option<egui::Context>>>, fallback: Option<&egui::Context>) {
    if let Some(c) = fallback {
        c.request_repaint();
    } else if let Ok(guard) = shared.lock() {
        if let Some(ref c) = *guard {
            c.request_repaint();
        }
    }
}

/// Deterministic scrobble threshold tracker (`>= 50%` or `>= 240s`, min 30s track).
#[derive(Debug, Default)]
pub struct ScrobbleTracker {
    active_key: Option<String>,
    played_secs: f64,
    last_pos_secs: f64,
    start_sent: bool,
    scrobble_sent: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScrobbleActions {
    pub fire_track_start: bool,
    pub fire_scrobble: bool,
}

pub fn should_scrobble(duration_secs: f64, played_secs: f64) -> bool {
    duration_secs >= 30.0 && (played_secs >= duration_secs * 0.5 || played_secs >= 240.0)
}

impl ScrobbleTracker {
    pub fn tick(
        &mut self,
        track: Option<&PluginTrackInfo>,
        track_key: Option<&str>,
        is_playing: bool,
        pos_secs: f64,
        dt_secs: f64,
    ) -> ScrobbleActions {
        let mut actions = ScrobbleActions::default();
        let (Some(track), Some(key)) = (track, track_key) else {
            self.active_key = None;
            self.played_secs = 0.0;
            self.last_pos_secs = 0.0;
            self.start_sent = false;
            self.scrobble_sent = false;
            return actions;
        };

        let wrapped_repeat = is_playing && pos_secs + 5.0 < self.last_pos_secs && self.last_pos_secs > 15.0;
        if self.active_key.as_deref() != Some(key) || wrapped_repeat {
            self.active_key = Some(key.to_string());
            self.played_secs = 0.0;
            self.last_pos_secs = pos_secs;
            self.start_sent = false;
            self.scrobble_sent = false;
        }

        if is_playing {
            self.played_secs += dt_secs.clamp(0.0, 2.0);
            self.last_pos_secs = pos_secs;
            if !self.start_sent && self.played_secs >= 2.0 {
                self.start_sent = true;
                actions.fire_track_start = true;
            }
            if !self.scrobble_sent && should_scrobble(track.duration_secs, self.played_secs) {
                self.scrobble_sent = true;
                actions.fire_scrobble = true;
            }
        }

        actions
    }
}

fn spawn_plugin_worker(
    shared_ctx: Arc<Mutex<Option<egui::Context>>>,
) -> (mpsc::Sender<WorkerJob>, mpsc::Receiver<WorkerOutcome>) {
    let (job_tx, job_rx) = mpsc::channel::<WorkerJob>();
    let (res_tx, res_rx) = mpsc::channel::<WorkerOutcome>();

    std::thread::spawn(move || {
        let discord_ipc: Arc<Mutex<Box<dyn DiscordIpcTransport>>> =
            Arc::new(Mutex::new(Box::new(NativeDiscordIpc::new())));

        while let Ok(job) = job_rx.recv() {
            match job {
                WorkerJob::PlaybackEvent {
                    hook_name,
                    track,
                    targets,
                    ctx,
                } => {
                    for snap in targets {
                        let exec_ctx = LuaExecutionContext::with_default_http(
                            &snap.id,
                            snap.allowed_hosts.clone(),
                            snap.config_values.clone(),
                            Arc::clone(&snap.logs),
                        );
                        let err = run_playback_hook(&snap.script, hook_name, &track, &exec_ctx).err();
                        let _ = res_tx.send(WorkerOutcome::HookResult {
                            plugin_id: snap.id,
                            err,
                        });
                    }
                    request_shared_repaint(&shared_ctx, ctx.as_ref());
                }
                WorkerJob::IdentifyMetadata {
                    track,
                    db,
                    targets,
                    ctx,
                } => {
                    let filename = Path::new(&track.path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let info = PluginTrackInfo {
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        album: track.album.clone(),
                        duration_secs: track.duration_secs,
                        filename,
                    };
                    let mut final_res: Result<Option<(Track, String)>, String> = Ok(None);
                    let transport = UreqTransport::new();

                    for snap in targets {
                        let exec_ctx = LuaExecutionContext::with_default_http(
                            &snap.id,
                            snap.allowed_hosts.clone(),
                            snap.config_values.clone(),
                            Arc::clone(&snap.logs),
                        );
                        match run_identify_track(&snap.script, &info, &exec_ctx) {
                            Ok(Some(patch)) => {
                                let cover_bytes = patch.cover_url.as_deref().and_then(|url| {
                                    match validate_cover_download_url(url, &snap.allowed_hosts) {
                                        Ok(valid) => match transport.fetch_bytes(valid.as_str()) {
                                            Ok(bytes) => Some(bytes),
                                            Err(e) => {
                                                snap.logs.push("WARN", format!("Cover fetch failed: {e}"));
                                                None
                                            }
                                        },
                                        Err(e) => {
                                            snap.logs.push("WARN", format!("Blocked cover URL: {e}"));
                                            None
                                        }
                                    }
                                });
                                let applied = crate::library::tag_editor::apply_plugin_metadata_patch(
                                    &db,
                                    &track,
                                    &patch,
                                    cover_bytes,
                                );
                                let _ = res_tx.send(WorkerOutcome::HookResult {
                                    plugin_id: snap.id,
                                    err: None,
                                });
                                final_res = applied.map(|t| Some((t, snap.name)));
                                break;
                            }
                            Ok(None) => {
                                let _ = res_tx.send(WorkerOutcome::HookResult {
                                    plugin_id: snap.id,
                                    err: None,
                                });
                            }
                            Err(e) => {
                                let _ = res_tx.send(WorkerOutcome::HookResult {
                                    plugin_id: snap.id,
                                    err: Some(e.clone()),
                                });
                                final_res = Err(e);
                            }
                        }
                    }

                    let _ = res_tx.send(WorkerOutcome::IdentifyFinished {
                        result: Box::new(final_res),
                    });
                    request_shared_repaint(&shared_ctx, ctx.as_ref());
                }
                WorkerJob::PresenceUpdate { state, targets } => {
                    for snap in targets {
                        let exec_ctx = LuaExecutionContext::with_default_http(
                            &snap.id,
                            snap.allowed_hosts.clone(),
                            snap.config_values.clone(),
                            Arc::clone(&snap.logs),
                        )
                        .with_discord_rpc(snap.allow_discord_rpc, Some(Arc::clone(&discord_ipc)));
                        let err = run_presence_update(&snap.script, &state, &exec_ctx).err();
                        let _ = res_tx.send(WorkerOutcome::HookResult {
                            plugin_id: snap.id,
                            err,
                        });
                    }
                    request_shared_repaint(&shared_ctx, None);
                }
                WorkerJob::PresenceClear {
                    targets,
                    disconnect,
                    done_tx,
                } => {
                    for snap in targets {
                        let exec_ctx = LuaExecutionContext::with_default_http(
                            &snap.id,
                            snap.allowed_hosts.clone(),
                            snap.config_values.clone(),
                            Arc::clone(&snap.logs),
                        )
                        .with_discord_rpc(snap.allow_discord_rpc, Some(Arc::clone(&discord_ipc)));
                        let err = run_presence_clear(&snap.script, &exec_ctx).err();
                        let _ = res_tx.send(WorkerOutcome::HookResult {
                            plugin_id: snap.id,
                            err,
                        });
                    }
                    if let Ok(mut ipc) = discord_ipc.lock() {
                        if disconnect {
                            ipc.disconnect();
                        } else {
                            let _ = ipc.clear_activity();
                        }
                    }
                    if let Some(tx) = done_tx {
                        let _ = tx.send(());
                    }
                    request_shared_repaint(&shared_ctx, None);
                }
            }
        }
    });

    (job_tx, res_rx)
}

/// Manages discovered plugins, async reloads, off-UI-thread Lua workers, and hot-reloading.
pub struct PluginManager {
    plugins_dir: PathBuf,
    plugins: Vec<InstalledPlugin>,
    reload_rx: Option<mpsc::Receiver<Vec<InstalledPlugin>>>,
    watched_plugin_id: Option<String>,
    watcher_stop: Option<Arc<AtomicBool>>,
    hot_reload_rx: Option<mpsc::Receiver<HotReloadEvent>>,
    vis_watched_plugin_id: Option<String>,
    vis_watcher_stop: Option<Arc<AtomicBool>>,
    vis_hot_reload_rx: Option<mpsc::Receiver<VisualizerReloadEvent>>,
    dsp_bridge: Option<Arc<PluginDspBridge>>,
    dsp_watchers_key: Vec<String>,
    dsp_watcher_stop: Option<Arc<AtomicBool>>,
    dsp_hot_reload_rx: Option<mpsc::Receiver<DspReloadEvent>>,
    visualizer_renderer: Arc<Mutex<GlVisualizerRenderer>>,
    presence_tracker: PresenceTracker,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
    lyrics_handle: PluginLyricsHandle,
    worker_tx: Option<mpsc::Sender<WorkerJob>>,
    worker_rx: Option<mpsc::Receiver<WorkerOutcome>>,
}

impl Drop for PluginManager {
    fn drop(&mut self) {
        self.stop_watcher();
        self.stop_visualizer_watcher();
        self.stop_dsp_watchers();
        self.worker_tx.take();
    }
}

impl PluginManager {
    pub fn new(plugins_dir: PathBuf, disabled_ids: &[String]) -> Self {
        let _ = fs::create_dir_all(&plugins_dir);
        let plugins = scan_plugins_dir(&plugins_dir, disabled_ids);
        let lyrics_handle = Arc::new(RwLock::new(Vec::new()));
        let repaint_ctx = Arc::new(Mutex::new(None));
        let (worker_tx, worker_rx) = spawn_plugin_worker(Arc::clone(&repaint_ctx));
        let mgr = Self {
            plugins_dir,
            plugins,
            reload_rx: None,
            watched_plugin_id: None,
            watcher_stop: None,
            hot_reload_rx: None,
            vis_watched_plugin_id: None,
            vis_watcher_stop: None,
            vis_hot_reload_rx: None,
            dsp_bridge: None,
            dsp_watchers_key: Vec::new(),
            dsp_watcher_stop: None,
            dsp_hot_reload_rx: None,
            visualizer_renderer: Arc::new(Mutex::new(GlVisualizerRenderer::new())),
            presence_tracker: PresenceTracker::default(),
            repaint_ctx,
            lyrics_handle,
            worker_tx: Some(worker_tx),
            worker_rx: Some(worker_rx),
        };
        mgr.sync_lyrics_handle();
        mgr
    }

    pub fn default_in_app_data(disabled_ids: &[String]) -> Self {
        Self::new(plugins_dir(), disabled_ids)
    }

    pub fn set_repaint_ctx(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.repaint_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    pub fn empty_for_tests() -> Self {
        Self {
            plugins_dir: PathBuf::new(),
            plugins: Vec::new(),
            reload_rx: None,
            watched_plugin_id: None,
            watcher_stop: None,
            hot_reload_rx: None,
            vis_watched_plugin_id: None,
            vis_watcher_stop: None,
            vis_hot_reload_rx: None,
            dsp_bridge: None,
            dsp_watchers_key: Vec::new(),
            dsp_watcher_stop: None,
            dsp_hot_reload_rx: None,
            visualizer_renderer: Arc::new(Mutex::new(GlVisualizerRenderer::new())),
            presence_tracker: PresenceTracker::default(),
            repaint_ctx: Arc::new(Mutex::new(None)),
            lyrics_handle: Arc::new(RwLock::new(Vec::new())),
            worker_tx: None,
            worker_rx: None,
        }
    }

    pub fn lyrics_handle(&self) -> PluginLyricsHandle {
        Arc::clone(&self.lyrics_handle)
    }

    pub fn has_capability(&self, cap: &str) -> bool {
        self.plugins.iter().any(|p| {
            p.enabled
                && p.status == PluginStatus::Loaded
                && p.kind == PluginKind::Lua
                && p.capabilities.iter().any(|c| c.eq_ignore_ascii_case(cap))
        })
    }

    fn lua_snapshots_for_capability(&self, cap: &str) -> Vec<LuaPluginSnapshot> {
        self.plugins
            .iter()
            .filter_map(|p| {
                if p.enabled
                    && p.status == PluginStatus::Loaded
                    && p.kind == PluginKind::Lua
                    && p.capabilities.iter().any(|c| c.eq_ignore_ascii_case(cap))
                {
                    p.lua_script.as_ref().map(|script| LuaPluginSnapshot {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        script: script.clone(),
                        allowed_hosts: p.parsed_permissions.http_hosts.clone(),
                        allow_discord_rpc: p.parsed_permissions.discord_rpc,
                        config_values: p.config_values.clone(),
                        capabilities: p.capabilities.clone(),
                        logs: Arc::clone(&p.logs),
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    fn sync_lyrics_handle(&self) {
        let snaps = self.lua_snapshots_for_capability("lyrics");
        if let Ok(mut guard) = self.lyrics_handle.write() {
            *guard = snaps;
        }
    }

    /// Loads saved SQLite `[settings]` overrides into all discovered plugins.
    pub fn load_all_settings(&mut self, db: &Database) {
        for p in &mut self.plugins {
            let mut merged = default_config_map(&p.setting_schemas);
            if let Ok(saved) = db.get_plugin_settings(&p.id) {
                for (k, v) in saved {
                    merged.insert(k, v);
                }
            }
            p.config_values = merged;
            if let Some(ref bank) = p.dsp_param_bank {
                sync_dsp_bank_from_values(bank, &p.dsp_param_indices, &p.config_values);
            }
        }
        self.sync_lyrics_handle();
    }

    pub fn update_plugin_settings(&mut self, plugin_id: &str, saved: HashMap<String, String>) {
        if let Some(p) = self
            .plugins
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(plugin_id))
        {
            let mut merged = default_config_map(&p.setting_schemas);
            for (k, v) in saved {
                merged.insert(k, v);
            }
            p.config_values = merged;
            if let Some(ref bank) = p.dsp_param_bank {
                sync_dsp_bank_from_values(bank, &p.dsp_param_indices, &p.config_values);
            }
        }
        self.sync_lyrics_handle();
    }

    pub fn attach_dsp_bridge(&mut self, bridge: Arc<PluginDspBridge>) {
        self.dsp_bridge = Some(bridge);
    }

    pub fn set_dsp_bypass_all(&self, bypass: bool) {
        if let Some(ref bridge) = self.dsp_bridge {
            bridge.set_bypass_all(bypass);
        }
    }

    pub fn active_dsp_count(&self, cfg: &AppConfig) -> usize {
        cfg.plugins
            .active_dsp_plugin_ids
            .iter()
            .filter(|id| {
                self.plugins.iter().any(|p| {
                    p.enabled
                        && p.kind == PluginKind::Dsp
                        && p.status == PluginStatus::Loaded
                        && p.id.eq_ignore_ascii_case(id)
                })
            })
            .count()
    }

    pub fn set_dsp_param_live(&mut self, plugin_id: &str, key: &str, value: f32) {
        if let Some(p) = self
            .plugins
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(plugin_id))
        {
            p.config_values.insert(key.to_string(), format!("{value:.4}"));
            if let (Some(bank), Some(&idx)) = (
                p.dsp_param_bank.as_ref(),
                p.dsp_param_indices.get(key),
            ) {
                bank.set(idx, value);
            }
        }
    }

    /// Rebuilds the active lock-free `SafeDspChain` from `cfg.plugins.active_dsp_plugin_ids`.
    /// Untrusted/modified native binaries, missing plugins, and faulted plugins are never loaded
    /// and are pruned cleanly from `active_dsp_plugin_ids`.
    pub fn sync_dsp_chain(&mut self, cfg: &mut AppConfig) -> Option<String> {
        let mut slots = Vec::new();
        let mut telemetries = Vec::new();
        let mut retained_ids = Vec::new();
        let mut pruned_msg: Option<String> = None;

        for active_id in cfg.plugins.active_dsp_plugin_ids.clone() {
            let Some(p) = self
                .plugins
                .iter_mut()
                .find(|p| p.id.eq_ignore_ascii_case(&active_id))
            else {
                pruned_msg.get_or_insert_with(|| {
                    format!("DSP plugin '{active_id}' missing; removed from active chain.")
                });
                continue;
            };

            if !p.enabled || p.kind != PluginKind::Dsp || p.status != PluginStatus::Loaded {
                continue;
            }

            let bank = p
                .dsp_param_bank
                .get_or_insert_with(|| Arc::new(AtomicParamBank::new()))
                .clone();
            sync_dsp_bank_from_values(&bank, &p.dsp_param_indices, &p.config_values);

            if p.is_native_dsp {
                if !p.parsed_permissions.native_code {
                    let msg = format!(
                        "Native DSP '{}' lacks [permissions].native_code = true",
                        p.name
                    );
                    p.logs.push("ERROR", &msg);
                    p.status = PluginStatus::Error(msg.clone());
                    pruned_msg.get_or_insert(msg);
                    continue;
                }
                let Some(ref entry_path) = p.entry_path else {
                    continue;
                };
                let sha_now = match compute_file_sha256(entry_path) {
                    Ok(h) => {
                        p.binary_sha256 = Some(h.clone());
                        h
                    }
                    Err(e) => {
                        p.logs.push("ERROR", &e);
                        p.status = PluginStatus::Error(e.clone());
                        pruned_msg.get_or_insert(e);
                        continue;
                    }
                };
                if !cfg.is_native_plugin_trusted(&p.id, &sha_now) {
                    let msg = format!(
                        "Native DSP '{}' is untrusted or changed on disk; re-approval required.",
                        p.name
                    );
                    p.logs.push("WARN", &msg);
                    pruned_msg.get_or_insert(msg);
                    continue;
                }
                match CAbiDspProcessor::load_from_library(entry_path, &sha_now, 48_000, 2, bank) {
                    Ok(proc) => {
                        let (slot, tel) = SafeDspSlot::new(&p.id, Box::new(proc), 48_000, 2);
                        slots.push(slot);
                        telemetries.push(tel);
                        retained_ids.push(p.id.clone());
                    }
                    Err(e) => {
                        p.logs.push("ERROR", &e);
                        p.status = PluginStatus::Error(e.clone());
                        pruned_msg.get_or_insert(e);
                    }
                }
            } else if let Some(ref spec) = p.dsp_spec {
                let proc =
                    DeclarativeDspProcessor::from_spec(spec, &p.dsp_param_indices, bank, 48_000);
                let (slot, tel) = SafeDspSlot::new(&p.id, Box::new(proc), 48_000, 2);
                slots.push(slot);
                telemetries.push(tel);
                retained_ids.push(p.id.clone());
            }
        }

        if retained_ids != cfg.plugins.active_dsp_plugin_ids {
            cfg.plugins.active_dsp_plugin_ids = retained_ids;
            let _ = cfg.save();
        }

        if let Some(ref bridge) = self.dsp_bridge {
            bridge.set_bypass_all(cfg.plugins.dsp_bypass_all);
            bridge.swap_chain(SafeDspChain::from_slots(slots), telemetries);
        }

        pruned_msg
    }

    pub fn emit_playback_event(
        &self,
        hook_name: &'static str,
        track: PluginTrackInfo,
        ctx: Option<egui::Context>,
    ) {
        let targets = self.lua_snapshots_for_capability("scrobble");
        if targets.is_empty() {
            return;
        }
        if let Some(ref tx) = self.worker_tx {
            let _ = tx.send(WorkerJob::PlaybackEvent {
                hook_name,
                track,
                targets,
                ctx,
            });
        }
    }

    pub fn identify_track_async(&self, track: Track, db: Database, ctx: egui::Context) -> bool {
        let targets = self.lua_snapshots_for_capability("metadata");
        if targets.is_empty() {
            return false;
        }
        if let Some(ref tx) = self.worker_tx {
            tx.send(WorkerJob::IdentifyMetadata {
                track,
                db,
                targets,
                ctx: Some(ctx),
            })
            .is_ok()
        } else {
            false
        }
    }

    fn record_hook_outcome(
        &mut self,
        plugin_id: &str,
        err: Option<String>,
        cfg: &mut AppConfig,
    ) -> Option<String> {
        let p = self
            .plugins
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(plugin_id))?;

        match err {
            None => {
                p.consecutive_failures = 0;
                None
            }
            Some(msg) => {
                p.consecutive_failures = p.consecutive_failures.saturating_add(1);
                p.logs.push("ERROR", &msg);
                if p.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                    p.enabled = false;
                    let disable_msg = format!(
                        "Plugin '{}' disabled after {} consecutive errors: {msg}",
                        p.name, p.consecutive_failures
                    );
                    p.status = PluginStatus::Error(disable_msg.clone());
                    cfg.set_plugin_enabled(&p.id, false);
                    let _ = cfg.save();
                    self.sync_lyrics_handle();
                    Some(disable_msg)
                } else {
                    None
                }
            }
        }
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }

    pub fn plugins(&self) -> &[InstalledPlugin] {
        &self.plugins
    }

    pub fn is_reloading(&self) -> bool {
        self.reload_rx.is_some()
    }

    pub fn enabled_theme_plugins(&self) -> Vec<(&InstalledPlugin, &Theme)> {
        self.plugins
            .iter()
            .filter_map(|p| {
                if p.enabled && p.status == PluginStatus::Loaded && p.kind == PluginKind::Theme {
                    p.loaded_theme.as_ref().map(|t| (p, t))
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn active_theme_for(&self, active_plugin_id: Option<&str>) -> Option<Theme> {
        let target_id = active_plugin_id?;
        self.plugins.iter().find_map(|p| {
            if p.enabled
                && p.status == PluginStatus::Loaded
                && p.id.eq_ignore_ascii_case(target_id)
            {
                p.loaded_theme.clone()
            } else {
                None
            }
        })
    }

    pub fn enabled_visualizer_plugins(&self) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .filter_map(|p| {
                if p.enabled
                    && p.status == PluginStatus::Loaded
                    && p.kind == PluginKind::Visualizer
                    && p.loaded_shader.is_some()
                {
                    Some((p.id.clone(), p.name.clone()))
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn active_visualizer_for<'a>(
        &'a self,
        active_plugin_id: Option<&str>,
    ) -> Option<(&'a str, u64, &'a str)> {
        let target_id = active_plugin_id?;
        self.plugins.iter().find_map(|p| {
            if p.enabled
                && p.status == PluginStatus::Loaded
                && p.kind == PluginKind::Visualizer
                && p.id.eq_ignore_ascii_case(target_id)
            {
                p.loaded_shader
                    .as_deref()
                    .map(|src| (p.id.as_str(), p.shader_revision, src))
            } else {
                None
            }
        })
    }

    pub fn visualizer_renderer(&self) -> Arc<Mutex<GlVisualizerRenderer>> {
        Arc::clone(&self.visualizer_renderer)
    }

    pub fn destroy_visualizer_gl(&self, gl: &eframe::glow::Context) {
        if let Ok(mut guard) = self.visualizer_renderer.lock() {
            guard.destroy(gl);
        }
    }

    pub fn tick_presence(&mut self, current: Option<PluginPresenceState>) {
        self.tick_presence_at(Instant::now(), current);
    }

    pub fn tick_presence_at(&mut self, now: Instant, current: Option<PluginPresenceState>) {
        if !self.has_capability("presence") {
            let _ = self.presence_tracker.update(now, None);
            return;
        }
        match self.presence_tracker.update(now, current) {
            PresenceAction::None => {}
            PresenceAction::EmitUpdate(state) => {
                let targets = self.lua_snapshots_for_capability("presence");
                if !targets.is_empty() {
                    if let Some(ref tx) = self.worker_tx {
                        let _ = tx.send(WorkerJob::PresenceUpdate { state, targets });
                    }
                }
            }
            PresenceAction::EmitClear => {
                self.emit_presence_clear(false);
            }
        }
    }

    pub fn emit_presence_clear(&self, disconnect: bool) {
        let targets = self.lua_snapshots_for_capability("presence");
        self.dispatch_presence_clear(targets, disconnect, None);
    }

    pub fn shutdown_presence(&self) {
        let targets = self.lua_snapshots_for_capability("presence");
        let (done_tx, done_rx) = mpsc::channel();
        if self.dispatch_presence_clear(targets, true, Some(done_tx)) {
            let _ = done_rx.recv_timeout(Duration::from_millis(500));
        }
    }

    fn dispatch_presence_clear(
        &self,
        targets: Vec<LuaPluginSnapshot>,
        disconnect: bool,
        done_tx: Option<mpsc::Sender<()>>,
    ) -> bool {
        if let Some(ref tx) = self.worker_tx {
            tx.send(WorkerJob::PresenceClear {
                targets,
                disconnect,
                done_tx,
            })
            .is_ok()
        } else {
            false
        }
    }

    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        let mut presence_snap_to_clear: Option<LuaPluginSnapshot> = None;
        {
            let Some(plugin) = self
                .plugins
                .iter_mut()
                .find(|p| p.id.eq_ignore_ascii_case(id))
            else {
                return;
            };

            if !enabled
                && plugin.enabled
                && plugin.status == PluginStatus::Loaded
                && plugin.kind == PluginKind::Lua
                && plugin
                    .capabilities
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case("presence"))
            {
                if let Some(ref script) = plugin.lua_script {
                    presence_snap_to_clear = Some(LuaPluginSnapshot {
                        id: plugin.id.clone(),
                        name: plugin.name.clone(),
                        script: script.clone(),
                        allowed_hosts: plugin.parsed_permissions.http_hosts.clone(),
                        allow_discord_rpc: plugin.parsed_permissions.discord_rpc,
                        config_values: plugin.config_values.clone(),
                        capabilities: plugin.capabilities.clone(),
                        logs: Arc::clone(&plugin.logs),
                    });
                }
            }

            plugin.enabled = enabled;
            if !plugin.kind.is_supported() {
                return;
            }

            if !enabled {
                plugin.status = PluginStatus::Disabled;
                plugin.loaded_theme = None;
                plugin.loaded_shader = None;
            } else {
                match plugin.kind {
                    PluginKind::Theme => {
                        if let Some(ref entry_path) = plugin.entry_path {
                            match load_plugin_theme_from_path(entry_path, &plugin.name) {
                                Ok(theme) => {
                                    plugin.loaded_theme = Some(theme);
                                    plugin.status = PluginStatus::Loaded;
                                }
                                Err(err) => {
                                    plugin.loaded_theme = None;
                                    plugin.status = PluginStatus::Error(err);
                                }
                            }
                        }
                    }
                    PluginKind::Visualizer => {
                        if let Some(ref entry_path) = plugin.entry_path {
                            match load_visualizer_shader_from_path(entry_path) {
                                Ok(shader) => {
                                    plugin.loaded_shader = Some(shader);
                                    plugin.shader_revision = plugin.shader_revision.saturating_add(1).max(1);
                                    plugin.status = PluginStatus::Loaded;
                                    if let Ok(mut r) = self.visualizer_renderer.lock() {
                                        r.clear_plugin_failure(&plugin.id);
                                    }
                                }
                                Err(err) => {
                                    plugin.loaded_shader = None;
                                    plugin.status = PluginStatus::Error(err);
                                }
                            }
                        }
                    }
                    PluginKind::Dsp => {
                        if let Some(ref entry_path) = plugin.entry_path {
                            if plugin.is_native_dsp {
                                match compute_file_sha256(entry_path) {
                                    Ok(sha) => {
                                        plugin.binary_sha256 = Some(sha);
                                        plugin.status = PluginStatus::Loaded;
                                    }
                                    Err(err) => {
                                        plugin.binary_sha256 = None;
                                        plugin.status = PluginStatus::Error(err);
                                    }
                                }
                            } else {
                                match load_declarative_dsp_from_path(entry_path) {
                                    Ok(spec) => {
                                        plugin.dsp_spec = Some(spec);
                                        plugin.status = PluginStatus::Loaded;
                                    }
                                    Err(err) => {
                                        plugin.dsp_spec = None;
                                        plugin.status = PluginStatus::Error(err);
                                    }
                                }
                            }
                        }
                    }
                    PluginKind::Lua => {
                        plugin.consecutive_failures = 0;
                        if let Some(ref script) = plugin.lua_script {
                            let val_ctx = LuaExecutionContext {
                                plugin_id: plugin.id.clone(),
                                allowed_hosts: Vec::new(),
                                allow_discord_rpc: false,
                                config_values: plugin.config_values.clone(),
                                transport: Arc::new(RejectAllTransport),
                                discord_ipc: None,
                                logs: Arc::clone(&plugin.logs),
                                timeout: Duration::from_secs(1),
                            };
                            match validate_lua_plugin_script(script, &val_ctx) {
                                Ok(()) => plugin.status = PluginStatus::Loaded,
                                Err(err) => plugin.status = PluginStatus::Error(err),
                            }
                        }
                    }
                    PluginKind::Unknown(_) => {}
                }
            }
        }

        if let Some(snap) = presence_snap_to_clear {
            self.dispatch_presence_clear(vec![snap], false, None);
        }
        self.sync_lyrics_handle();
    }

    pub fn reload_sync(&mut self, disabled_ids: &[String]) {
        let prev_cfg: HashMap<String, HashMap<String, String>> = self
            .plugins
            .iter()
            .map(|p| (p.id.clone(), p.config_values.clone()))
            .collect();
        let _ = fs::create_dir_all(&self.plugins_dir);
        let mut scanned = scan_plugins_dir(&self.plugins_dir, disabled_ids);
        for p in &mut scanned {
            if let Some(cfg_map) = prev_cfg.get(&p.id) {
                p.config_values = cfg_map.clone();
            }
        }
        self.plugins = scanned;
        self.sync_lyrics_handle();
    }

    pub fn reload_async(&mut self, disabled_ids: Vec<String>, ctx: egui::Context) {
        let dir = self.plugins_dir.clone();
        let (tx, rx) = mpsc::channel();
        self.reload_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = fs::create_dir_all(&dir);
            let scanned = scan_plugins_dir(&dir, &disabled_ids);
            let _ = tx.send(scanned);
            ctx.request_repaint();
        });
    }

    fn stop_watcher(&mut self) {
        if let Some(flag) = self.watcher_stop.take() {
            flag.store(true, Ordering::Release);
        }
        self.watched_plugin_id = None;
        self.hot_reload_rx = None;
    }

    fn stop_visualizer_watcher(&mut self) {
        if let Some(flag) = self.vis_watcher_stop.take() {
            flag.store(true, Ordering::Release);
        }
        self.vis_watched_plugin_id = None;
        self.vis_hot_reload_rx = None;
    }

    fn stop_dsp_watchers(&mut self) {
        if let Some(flag) = self.dsp_watcher_stop.take() {
            flag.store(true, Ordering::Release);
        }
        self.dsp_watchers_key.clear();
        self.dsp_hot_reload_rx = None;
    }

    /// Starts or updates the lightweight background ~1 s poller for active declarative `dsp.toml` plugins.
    pub fn sync_active_dsp_watchers(&mut self, cfg: &AppConfig, ctx: Option<egui::Context>) {
        let mut targets: Vec<(String, PathBuf)> = cfg
            .plugins
            .active_dsp_plugin_ids
            .iter()
            .filter_map(|id| {
                self.plugins.iter().find_map(|p| {
                    if p.enabled
                        && p.status == PluginStatus::Loaded
                        && p.kind == PluginKind::Dsp
                        && !p.is_native_dsp
                        && p.id.eq_ignore_ascii_case(id)
                    {
                        p.entry_path.as_ref().map(|path| (p.id.clone(), path.clone()))
                    } else {
                        None
                    }
                })
            })
            .collect();
        targets.sort_by(|a, b| a.0.cmp(&b.0));

        if targets.is_empty() {
            self.stop_dsp_watchers();
            return;
        }

        let new_key: Vec<String> = targets.iter().map(|(id, _)| id.to_ascii_lowercase()).collect();
        if self.dsp_watchers_key == new_key {
            return;
        }

        self.stop_dsp_watchers();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let shared_ctx = Arc::clone(&self.repaint_ctx);

        type WatchEntry = (String, PathBuf, Option<(SystemTime, u64)>);
        let initial: Vec<WatchEntry> = targets
            .into_iter()
            .map(|(id, path)| {
                let stamp = fs::metadata(&path)
                    .ok()
                    .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
                (id, path, stamp)
            })
            .collect();

        self.dsp_watchers_key = new_key;
        self.dsp_watcher_stop = Some(stop);
        self.dsp_hot_reload_rx = Some(rx);

        std::thread::spawn(move || {
            let mut entries = initial;
            while !stop_bg.load(Ordering::Acquire) {
                for _ in 0..10 {
                    if stop_bg.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }

                for (plugin_id, path, last_stamp) in &mut entries {
                    if !path.exists() {
                        let _ = tx.send(DspReloadEvent::Removed {
                            plugin_id: plugin_id.clone(),
                        });
                        request_shared_repaint(&shared_ctx, ctx.as_ref());
                        *last_stamp = None;
                        continue;
                    }
                    let Ok(meta) = fs::metadata(&path) else {
                        continue;
                    };
                    let stamp = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
                    if *last_stamp == Some(stamp) {
                        continue;
                    }
                    *last_stamp = Some(stamp);
                    let evt = match load_declarative_dsp_from_path(path) {
                        Ok(spec) => DspReloadEvent::Updated {
                            plugin_id: plugin_id.clone(),
                            spec,
                        },
                        Err(message) => DspReloadEvent::ParseError {
                            plugin_id: plugin_id.clone(),
                            message,
                        },
                    };
                    if tx.send(evt).is_err() {
                        return;
                    }
                    request_shared_repaint(&shared_ctx, ctx.as_ref());
                }
            }
        });
    }

    /// Starts or updates the lightweight background mtime poller for the active custom visualizer.
    pub fn sync_active_visualizer_watcher(
        &mut self,
        active_plugin_id: Option<&str>,
        ctx: Option<egui::Context>,
    ) {
        let target = active_plugin_id.and_then(|id| {
            self.plugins.iter().find_map(|p| {
                if p.enabled
                    && p.status == PluginStatus::Loaded
                    && p.kind == PluginKind::Visualizer
                    && p.id.eq_ignore_ascii_case(id)
                {
                    p.entry_path.as_ref().map(|path| (p.id.clone(), path.clone()))
                } else {
                    None
                }
            })
        });

        let Some((plugin_id, entry_path)) = target else {
            self.stop_visualizer_watcher();
            return;
        };

        if self
            .vis_watched_plugin_id
            .as_deref()
            .is_some_and(|w| w.eq_ignore_ascii_case(&plugin_id))
        {
            return;
        }

        self.stop_visualizer_watcher();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let shared_ctx = Arc::clone(&self.repaint_ctx);
        let initial_stamp = fs::metadata(&entry_path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));

        self.vis_watched_plugin_id = Some(plugin_id.clone());
        self.vis_watcher_stop = Some(stop);
        self.vis_hot_reload_rx = Some(rx);

        std::thread::spawn(move || {
            let mut last_stamp = initial_stamp;
            while !stop_bg.load(Ordering::Acquire) {
                for _ in 0..10 {
                    if stop_bg.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }

                if !entry_path.exists() {
                    let _ = tx.send(VisualizerReloadEvent::Removed {
                        plugin_id: plugin_id.clone(),
                    });
                    request_shared_repaint(&shared_ctx, ctx.as_ref());
                    return;
                }

                if let Some(res) = poll_visualizer_file_change(&entry_path, &mut last_stamp) {
                    let evt = match res {
                        Ok(shader) => VisualizerReloadEvent::Updated {
                            plugin_id: plugin_id.clone(),
                            shader,
                        },
                        Err(message) => VisualizerReloadEvent::ReadError {
                            plugin_id: plugin_id.clone(),
                            message,
                        },
                    };
                    if tx.send(evt).is_err() {
                        return;
                    }
                    request_shared_repaint(&shared_ctx, ctx.as_ref());
                }
            }
        });
    }

    /// Starts or updates the lightweight background mtime poller for the active custom theme.
    pub fn sync_active_theme_watcher(
        &mut self,
        active_plugin_id: Option<&str>,
        ctx: Option<egui::Context>,
    ) {
        let target = active_plugin_id.and_then(|id| {
            self.plugins.iter().find_map(|p| {
                if p.enabled
                    && p.status == PluginStatus::Loaded
                    && p.kind == PluginKind::Theme
                    && p.id.eq_ignore_ascii_case(id)
                {
                    p.entry_path
                        .as_ref()
                        .map(|path| (p.id.clone(), p.name.clone(), path.clone()))
                } else {
                    None
                }
            })
        });

        let Some((plugin_id, fallback_name, entry_path)) = target else {
            self.stop_watcher();
            return;
        };

        if self
            .watched_plugin_id
            .as_deref()
            .is_some_and(|w| w.eq_ignore_ascii_case(&plugin_id))
        {
            return;
        }

        self.stop_watcher();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let initial_stamp = fs::metadata(&entry_path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));

        self.watched_plugin_id = Some(plugin_id.clone());
        self.watcher_stop = Some(stop);
        self.hot_reload_rx = Some(rx);

        std::thread::spawn(move || {
            let mut last_stamp = initial_stamp;
            while !stop_bg.load(Ordering::Acquire) {
                for _ in 0..10 {
                    if stop_bg.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }

                if !entry_path.exists() {
                    let _ = tx.send(HotReloadEvent::Removed {
                        plugin_id: plugin_id.clone(),
                    });
                    if let Some(ref c) = ctx {
                        c.request_repaint();
                    }
                    return;
                }

                if let Some(res) = poll_theme_file_change(&entry_path, &fallback_name, &mut last_stamp)
                {
                    let evt = match res {
                        Ok(theme) => HotReloadEvent::Updated {
                            plugin_id: plugin_id.clone(),
                            theme: Box::new(theme),
                        },
                        Err(message) => HotReloadEvent::ParseError {
                            plugin_id: plugin_id.clone(),
                            message,
                        },
                    };
                    if tx.send(evt).is_err() {
                        return;
                    }
                    if let Some(ref c) = ctx {
                        c.request_repaint();
                    }
                }
            }
        });
    }

    /// Drains async plugin reload and hot-reload events and reconciles active theme state.
    pub fn poll(&mut self, cfg: &mut AppConfig, ctx: Option<&egui::Context>) -> PluginPollResult {
        let mut out = PluginPollResult::default();

        if let Some(rx) = self.reload_rx.take() {
            match rx.try_recv() {
                Ok(mut scanned) => {
                    let prev_cfg: HashMap<String, HashMap<String, String>> = self
                        .plugins
                        .iter()
                        .map(|p| (p.id.clone(), p.config_values.clone()))
                        .collect();
                    for p in &mut scanned {
                        if let Some(cfg_map) = prev_cfg.get(&p.id) {
                            p.config_values = cfg_map.clone();
                        }
                    }
                    self.plugins = scanned;
                    self.sync_lyrics_handle();
                    out.reload_completed = true;
                    if let Some(active_id) = cfg.plugins.active_theme_plugin_id.clone() {
                        if self.active_theme_for(Some(&active_id)).is_none() {
                            cfg.plugins.active_theme_plugin_id = None;
                            let _ = cfg.save();
                            out.theme_updated = true;
                            out.toast_message = Some(format!(
                                "Theme plugin '{active_id}' unavailable; reverted to default dark theme."
                            ));
                        } else {
                            out.theme_updated = true;
                        }
                    }
                    if let Some(active_vis) = cfg.plugins.active_visualizer_plugin_id.clone() {
                        if self.active_visualizer_for(Some(&active_vis)).is_none() {
                            cfg.plugins.active_visualizer_plugin_id = None;
                            let _ = cfg.save();
                            out.visualizer_updated = true;
                            out.toast_message = Some(format!(
                                "Visualizer plugin '{active_vis}' unavailable; reverted to built-in visualizer."
                            ));
                        } else {
                            out.visualizer_updated = true;
                        }
                    }
                    self.stop_watcher();
                    self.sync_active_theme_watcher(
                        cfg.plugins.active_theme_plugin_id.as_deref(),
                        ctx.cloned(),
                    );
                    self.stop_visualizer_watcher();
                    self.sync_active_visualizer_watcher(
                        cfg.plugins.active_visualizer_plugin_id.as_deref(),
                        ctx.cloned(),
                    );
                    if let Some(msg) = self.sync_dsp_chain(cfg) {
                        out.toast_message.get_or_insert(msg);
                    }
                    self.stop_dsp_watchers();
                    self.sync_active_dsp_watchers(cfg, ctx.cloned());
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.reload_rx = Some(rx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }

        let mut events = Vec::new();
        if let Some(ref rx) = self.hot_reload_rx {
            while let Ok(evt) = rx.try_recv() {
                events.push(evt);
            }
        }

        for evt in events {
            match evt {
                HotReloadEvent::Updated { plugin_id, theme } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.loaded_theme = Some(*theme);
                        p.status = PluginStatus::Loaded;
                        out.theme_updated = true;
                        out.toast_message = Some(format!("Hot-reloaded theme '{}'", p.name));
                    }
                }
                HotReloadEvent::ParseError { plugin_id, message } => {
                    // Keep last valid loaded_theme intact while reporting syntax error
                    let display = self
                        .plugins
                        .iter()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                        .map(|p| p.name.as_str())
                        .unwrap_or(&plugin_id);
                    out.toast_message = Some(format!(
                        "Theme '{display}' reload error (kept previous palette): {message}"
                    ));
                }
                HotReloadEvent::Removed { plugin_id } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.loaded_theme = None;
                        p.status = PluginStatus::Error("Theme file was removed".to_string());
                    }
                    if cfg
                        .plugins
                        .active_theme_plugin_id
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&plugin_id))
                    {
                        cfg.plugins.active_theme_plugin_id = None;
                        let _ = cfg.save();
                        out.theme_updated = true;
                        out.toast_message = Some(
                            "Active theme plugin was removed; reverted to default dark theme."
                                .to_string(),
                        );
                    }
                    self.stop_watcher();
                }
            }
        }

        let mut vis_events = Vec::new();
        if let Some(ref rx) = self.vis_hot_reload_rx {
            while let Ok(evt) = rx.try_recv() {
                vis_events.push(evt);
            }
        }

        for evt in vis_events {
            match evt {
                VisualizerReloadEvent::Updated { plugin_id, shader } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.loaded_shader = Some(shader);
                        p.shader_revision = p.shader_revision.saturating_add(1).max(1);
                        p.status = PluginStatus::Loaded;
                        out.visualizer_updated = true;
                        out.toast_message = Some(format!("Hot-reloaded visualizer '{}'", p.name));
                    }
                }
                VisualizerReloadEvent::ReadError { plugin_id, message } => {
                    if let Some(p) = self
                        .plugins
                        .iter()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.logs.push("ERROR", &message);
                    }
                    let display = self
                        .plugins
                        .iter()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                        .map(|p| p.name.as_str())
                        .unwrap_or(&plugin_id);
                    out.toast_message = Some(format!(
                        "Visualizer '{display}' reload error (kept previous shader): {message}"
                    ));
                }
                VisualizerReloadEvent::Removed { plugin_id } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.loaded_shader = None;
                        p.status = PluginStatus::Error("Shader file was removed".to_string());
                    }
                    if cfg
                        .plugins
                        .active_visualizer_plugin_id
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&plugin_id))
                    {
                        cfg.plugins.active_visualizer_plugin_id = None;
                        let _ = cfg.save();
                        out.visualizer_updated = true;
                        out.toast_message = Some(
                            "Active visualizer plugin was removed; reverted to built-in visualizer."
                                .to_string(),
                        );
                    }
                    self.stop_visualizer_watcher();
                }
            }
        }

        // Drain retired DSP chains off audio thread & report any auto-bypassed NaN/Inf faults
        if let Some(ref bridge) = self.dsp_bridge {
            bridge.drain_retired();
            let faulted = bridge.take_faulted_plugin_ids();
            if !faulted.is_empty() {
                let err_msg = "DSP plugin emitted invalid audio (auto-bypassed)".to_string();
                let mut names = Vec::new();
                for fid in &faulted {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(fid))
                    {
                        p.logs.push("ERROR", &err_msg);
                        p.status = PluginStatus::Error(err_msg.clone());
                        names.push(p.name.clone());
                    }
                    cfg.set_dsp_plugin_active(fid, false);
                }
                let _ = cfg.save();
                self.sync_dsp_chain(cfg);
                self.sync_active_dsp_watchers(cfg, ctx.cloned());
                out.toast_message = Some(format!(
                    "{} ({})",
                    err_msg,
                    if names.is_empty() {
                        faulted.join(", ")
                    } else {
                        names.join(", ")
                    }
                ));
            }
        }

        let mut dsp_events = Vec::new();
        if let Some(ref rx) = self.dsp_hot_reload_rx {
            while let Ok(evt) = rx.try_recv() {
                dsp_events.push(evt);
            }
        }
        let mut rebuild_dsp = false;
        for evt in dsp_events {
            match evt {
                DspReloadEvent::Updated { plugin_id, spec } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.dsp_spec = Some(spec);
                        p.status = PluginStatus::Loaded;
                        rebuild_dsp = true;
                        out.toast_message = Some(format!("Hot-reloaded DSP '{}'", p.name));
                    }
                }
                DspReloadEvent::ParseError { plugin_id, message } => {
                    // Preserve last valid DSP chain while reporting syntax error
                    let mut display = plugin_id.clone();
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        display = p.name.clone();
                        p.logs.push("ERROR", &message);
                    }
                    out.toast_message = Some(format!(
                        "DSP '{display}' reload error (kept previous chain): {message}"
                    ));
                }
                DspReloadEvent::Removed { plugin_id } => {
                    if let Some(p) = self
                        .plugins
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
                    {
                        p.dsp_spec = None;
                        p.status = PluginStatus::Error("DSP entry file was removed".to_string());
                    }
                    cfg.set_dsp_plugin_active(&plugin_id, false);
                    let _ = cfg.save();
                    rebuild_dsp = true;
                    out.toast_message = Some(format!(
                        "DSP plugin '{plugin_id}' entry was removed; bypassed cleanly."
                    ));
                }
            }
        }
        if rebuild_dsp {
            self.sync_dsp_chain(cfg);
            self.sync_active_dsp_watchers(cfg, ctx.cloned());
        }

        if let Some((plugin_id, _rev, err_msg, fatal)) = self
            .visualizer_renderer
            .lock()
            .ok()
            .and_then(|mut r| {
                r.take_pending_error()
                    .map(|(id, rev, msg)| (id.clone(), rev, msg, r.has_failed_without_fallback(&id)))
            })
        {
            let mut plugin_label = plugin_id.clone();
            if let Some(p) = self
                .plugins
                .iter_mut()
                .find(|p| p.id.eq_ignore_ascii_case(&plugin_id))
            {
                plugin_label = p.name.clone();
                p.logs.push("ERROR", &err_msg);
                if fatal {
                    p.status = PluginStatus::Error(err_msg.clone());
                }
            }
            if fatal
                && cfg
                    .plugins
                    .active_visualizer_plugin_id
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&plugin_id))
            {
                cfg.plugins.active_visualizer_plugin_id = None;
                let _ = cfg.save();
                self.stop_visualizer_watcher();
                out.visualizer_updated = true;
                out.toast_message = Some(format!(
                    "Visualizer '{plugin_label}' compile error (reverted to built-in): {err_msg}"
                ));
            } else {
                out.toast_message = Some(format!(
                    "Visualizer '{plugin_label}' compile error (kept previous shader): {err_msg}"
                ));
            }
        }

        let mut worker_outcomes = Vec::new();
        if let Some(ref rx) = self.worker_rx {
            while let Ok(evt) = rx.try_recv() {
                worker_outcomes.push(evt);
            }
        }
        for outcome in worker_outcomes {
            match outcome {
                WorkerOutcome::HookResult { plugin_id, err } => {
                    if let Some(msg) = self.record_hook_outcome(&plugin_id, err, cfg) {
                        out.toast_message = Some(msg);
                    }
                }
                WorkerOutcome::IdentifyFinished { result } => match *result {
                    Ok(Some((updated, plugin_name))) => {
                        out.identified_track = Some(updated.clone());
                        out.toast_message = Some(format!(
                            "Identified '{}' via {plugin_name}",
                            updated.display_title()
                        ));
                    }
                    Ok(None) => {
                        out.toast_message =
                            Some("No metadata match found by enabled plugins".to_string());
                    }
                    Err(e) => {
                        out.toast_message = Some(format!("Plugin metadata lookup failed: {e}"));
                    }
                },
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;
    use tempfile::TempDir;

    fn write_theme_plugin(
        root: &Path,
        folder: &str,
        id: &str,
        name: &str,
        accent: &str,
    ) -> PathBuf {
        let pdir = root.join(folder);
        fs::create_dir_all(&pdir).unwrap();
        let manifest = format!(
            "id = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"theme\"\nentry = \"theme.toml\"\nauthor = \"Tester\"\ndescription = \"Test theme\"\n"
        );
        fs::write(pdir.join("plugin.toml"), manifest).unwrap();
        let theme_path = pdir.join("theme.toml");
        fs::write(
            &theme_path,
            format!("[colors]\nbackground = \"#111319\"\naccent = \"{accent}\"\n"),
        )
        .unwrap();
        theme_path
    }

    #[test]
    fn test_scan_fault_isolation_and_duplicate_id_rejection() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();

        // 1. Valid plugin
        write_theme_plugin(root, "01-valid", "com.test.valid", "Valid Theme", "#AA55FF");

        // 2. Duplicate ID
        write_theme_plugin(root, "02-dup", "com.test.valid", "Duplicate Theme", "#FF0000");

        // 3. Malformed TOML
        let bad_dir = root.join("03-malformed");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(bad_dir.join("plugin.toml"), "this is = [not valid").unwrap();

        // 4. Unsupported api_version
        let api_dir = root.join("04-bad-api");
        fs::create_dir_all(&api_dir).unwrap();
        fs::write(
            api_dir.join("plugin.toml"),
            "id = \"com.test.api2\"\nname = \"API 2\"\nversion = \"1.0\"\napi_version = \"2\"\nkind = \"theme\"\nentry = \"theme.toml\"\n",
        )
        .unwrap();

        // 5. Path traversal entry
        fs::write(root.join("evil.toml"), "accent = \"#FFFFFF\"\n").unwrap();
        let trav_dir = root.join("05-traversal");
        fs::create_dir_all(&trav_dir).unwrap();
        fs::write(
            trav_dir.join("plugin.toml"),
            "id = \"com.test.evil\"\nname = \"Evil\"\nversion = \"1.0\"\napi_version = \"1\"\nkind = \"theme\"\nentry = \"../evil.toml\"\n",
        )
        .unwrap();

        let list = scan_plugins_dir(root, &[]);
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].status, PluginStatus::Loaded);
        assert!(list[0].loaded_theme.is_some());

        assert!(matches!(list[1].status, PluginStatus::Error(ref m) if m.contains("Duplicate")));
        assert!(matches!(list[2].status, PluginStatus::Error(ref m) if m.contains("Invalid plugin.toml")));
        assert!(matches!(list[3].status, PluginStatus::Error(ref m) if m.contains("Unsupported api_version")));
        assert!(matches!(list[4].status, PluginStatus::Error(ref m) if m.contains("escapes")));
    }

    #[test]
    fn test_enable_disable_persistence_and_fallback_to_default_theme() {
        let dir = TempDir::new().unwrap();
        let plugins_root = dir.path().join("plugins");
        let cfg_path = dir.path().join("settings.json");
        write_theme_plugin(&plugins_root, "neon", "com.test.neon", "Neon", "#22DDAA");

        let mut cfg = AppConfig::default();
        cfg.set_theme_plugin("com.test.neon");
        cfg.save_to_path(&cfg_path).unwrap();

        let loaded_cfg = AppConfig::load_from_path(&cfg_path).unwrap();
        assert_eq!(
            loaded_cfg.plugins.active_theme_plugin_id.as_deref(),
            Some("com.test.neon")
        );

        let mut mgr = PluginManager::new(plugins_root.clone(), &loaded_cfg.plugins.disabled_plugin_ids);
        let active = mgr
            .active_theme_for(loaded_cfg.plugins.active_theme_plugin_id.as_deref())
            .expect("active custom theme loaded");
        assert_eq!(active.accent, Color32::from_rgb(0x22, 0xDD, 0xAA));

        // Disable active plugin -> persists disabled ID & clears active_theme_plugin_id
        let mut updated_cfg = loaded_cfg;
        updated_cfg.set_plugin_enabled("com.test.neon", false);
        updated_cfg.save_to_path(&cfg_path).unwrap();
        mgr.set_plugin_enabled("com.test.neon", false);

        let reloaded_cfg = AppConfig::load_from_path(&cfg_path).unwrap();
        assert!(!reloaded_cfg.is_plugin_enabled("com.test.neon"));
        assert_eq!(reloaded_cfg.plugins.active_theme_plugin_id, None);
        assert!(mgr
            .active_theme_for(reloaded_cfg.plugins.active_theme_plugin_id.as_deref())
            .is_none());

        // Also test fallback when plugin directory is deleted while still selected
        updated_cfg.set_plugin_enabled("com.test.neon", true);
        updated_cfg.set_theme_plugin("com.test.neon");
        fs::remove_dir_all(plugins_root.join("neon")).unwrap();
        mgr.reload_sync(&updated_cfg.plugins.disabled_plugin_ids);
        assert!(mgr
            .active_theme_for(updated_cfg.plugins.active_theme_plugin_id.as_deref())
            .is_none());
    }

    #[test]
    fn test_hot_reload_updates_palette_and_keeps_valid_on_syntax_error() {
        let dir = TempDir::new().unwrap();
        let theme_path = write_theme_plugin(dir.path(), "live", "com.test.live", "Live", "#4488FF");

        let mut mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        let initial = mgr.active_theme_for(Some("com.test.live")).unwrap();
        assert_eq!(initial.accent, Color32::from_rgb(0x44, 0x88, 0xFF));

        let mut stamp = None;
        let first = poll_theme_file_change(&theme_path, "Live", &mut stamp)
            .expect("initial read")
            .expect("valid");
        assert_eq!(first.accent, Color32::from_rgb(0x44, 0x88, 0xFF));

        // Update theme.toml with new accent (different length ensures stamp changes even on 1s FS)
        fs::write(
            &theme_path,
            "[colors]\nbackground = \"#101218\"\naccent = \"#EE9933\"\ntext_primary = \"#F4F4F6\"\n",
        )
        .unwrap();
        let updated = poll_theme_file_change(&theme_path, "Live", &mut stamp)
            .expect("detected update")
            .expect("valid updated palette");
        assert_eq!(updated.accent, Color32::from_rgb(0xEE, 0x99, 0x33));

        // Simulate transient syntax error mid-edit -> returns Err while manager retains last valid palette
        fs::write(&theme_path, "[colors\naccent = \"#00FF00\"").unwrap();
        let err = poll_theme_file_change(&theme_path, "Live", &mut stamp)
            .expect("detected broken edit")
            .unwrap_err();
        assert!(err.contains("Invalid theme.toml"));

        let mut cfg = AppConfig::default();
        cfg.set_theme_plugin("com.test.live");
        let (tx, rx) = mpsc::channel();
        mgr.hot_reload_rx = Some(rx);
        tx.send(HotReloadEvent::ParseError {
            plugin_id: "com.test.live".to_string(),
            message: err,
        })
        .unwrap();
        let poll_res = mgr.poll(&mut cfg, None);
        assert!(!poll_res.theme_updated);
        assert!(poll_res
            .toast_message
            .as_deref()
            .is_some_and(|m| m.contains("kept previous palette")));
        assert_eq!(
            mgr.active_theme_for(Some("com.test.live")).unwrap().accent,
            Color32::from_rgb(0x44, 0x88, 0xFF)
        );
    }

    #[test]
    fn test_scrobble_tracker_threshold_debounce_and_reset() {
        let mut tracker = ScrobbleTracker::default();
        let track = PluginTrackInfo {
            title: "Song A".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: 200.0,
            filename: "a.flac".to_string(),
        };

        // Below 2s debounce: neither start nor scrobble
        let a1 = tracker.tick(Some(&track), Some("a.flac"), true, 1.0, 1.0);
        assert_eq!(a1, ScrobbleActions { fire_track_start: false, fire_scrobble: false });

        // Cross 2s: fire_track_start once
        let a2 = tracker.tick(Some(&track), Some("a.flac"), true, 2.5, 1.5);
        assert_eq!(a2, ScrobbleActions { fire_track_start: true, fire_scrobble: false });

        // Paused does not advance scrobble timer
        let paused = tracker.tick(Some(&track), Some("a.flac"), false, 2.5, 2.0);
        assert_eq!(paused, ScrobbleActions::default());

        // Accumulate past 50% (100s of 200s): fires scrobble strictly once
        for step in 0..55 {
            let act = tracker.tick(Some(&track), Some("a.flac"), true, 3.0 + step as f64 * 2.0, 2.0);
            if step == 48 {
                assert!(act.fire_scrobble, "must scrobble once at 50%");
            } else {
                assert!(!act.fire_scrobble);
            }
        }

        // Repeat One wrap (>15s back to <5s) resets scrobble state cleanly
        let wrap = tracker.tick(Some(&track), Some("a.flac"), true, 1.0, 1.0);
        assert_eq!(wrap, ScrobbleActions::default());
        let after_wrap = tracker.tick(Some(&track), Some("a.flac"), true, 2.5, 1.5);
        assert!(after_wrap.fire_track_start);

        // Track shorter than 30s never scrobbles
        let short = PluginTrackInfo {
            duration_secs: 20.0,
            ..track
        };
        for _ in 0..20 {
            let act = tracker.tick(Some(&short), Some("short.flac"), true, 10.0, 1.5);
            assert!(!act.fire_scrobble);
        }
    }

    #[test]
    fn test_consecutive_failures_auto_disable_plugin() {
        let dir = TempDir::new().unwrap();
        let pdir = dir.path().join("flaky");
        fs::create_dir_all(&pdir).unwrap();
        fs::write(
            pdir.join("plugin.toml"),
            "id = \"com.test.flaky\"\nname = \"Flaky\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"lua\"\nentry = \"main.lua\"\ncapabilities = [\"scrobble\"]\n",
        )
        .unwrap();
        fs::write(pdir.join("main.lua"), "function on_scrobble(t) error('boom') end\n").unwrap();

        let mut mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        let mut cfg = AppConfig::default();

        assert!(mgr.record_hook_outcome("com.test.flaky", Some("boom 1".into()), &mut cfg).is_none());
        assert!(mgr.record_hook_outcome("com.test.flaky", Some("boom 2".into()), &mut cfg).is_none());
        let toast = mgr.record_hook_outcome("com.test.flaky", Some("boom 3".into()), &mut cfg);
        assert!(toast.is_some_and(|m| m.contains("disabled after 3")));
        assert!(!cfg.is_plugin_enabled("com.test.flaky"));
        assert!(!mgr.plugins()[0].enabled);
        assert!(matches!(mgr.plugins()[0].status, PluginStatus::Error(_)));
    }

    #[test]
    fn test_presence_tracker_debounce_seek_and_clear() {
        let mut tracker = PresenceTracker::default();
        let t0 = Instant::now();
        let base = PluginPresenceState {
            title: "Song A".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: 240,
            position_secs: 10,
            is_playing: true,
            source: "local".to_string(),
            now_secs: 1000,
        };

        // Track change starts 1s debounce window
        assert_eq!(
            tracker.update(t0, Some(base.clone())),
            PresenceAction::None
        );

        // Rapid seek (+45s) at +300ms resets the debounce window
        let mut seeked = base.clone();
        seeked.position_secs = 55;
        seeked.now_secs = 1000;
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(300), Some(seeked.clone())),
            PresenceAction::None
        );

        // Still inside 1s window from the seek (at +900ms total = 600ms after seek)
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(900), Some(seeked.clone())),
            PresenceAction::None
        );

        // Cross 1s since last seek -> emits once with updated state
        let mut settled = seeked.clone();
        settled.position_secs = 56;
        settled.now_secs = 1001;
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(1350), Some(settled.clone())),
            PresenceAction::EmitUpdate(settled.clone())
        );

        // Normal 1s progression does not emit again
        let mut tick = settled;
        tick.position_secs = 57;
        tick.now_secs = 1002;
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(2350), Some(tick)),
            PresenceAction::None
        );

        // Stop immediately emits EmitClear
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(2500), None),
            PresenceAction::EmitClear
        );
        // Subsequent None stays None
        assert_eq!(
            tracker.update(t0 + Duration::from_millis(2600), None),
            PresenceAction::None
        );
    }

    #[test]
    fn test_visualizer_discovery_fallback_and_hot_reload() {
        let dir = TempDir::new().unwrap();

        // 1. Escaping shader entry is isolated as Error
        let bad_dir = dir.path().join("bad-vis");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(dir.path().join("evil.glsl"), "void main() {}").unwrap();
        fs::write(
            bad_dir.join("plugin.toml"),
            "id = \"com.test.bad-vis\"\nname = \"Bad Vis\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"visualizer\"\nentry = \"../../evil.glsl\"\n",
        )
        .unwrap();

        // 2. Valid visualizer plugin loads cleanly
        let ok_dir = dir.path().join("aurora");
        fs::create_dir_all(&ok_dir).unwrap();
        let shader_path = ok_dir.join("shader.glsl");
        fs::write(
            ok_dir.join("plugin.toml"),
            "id = \"com.test.aurora\"\nname = \"Aurora\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"visualizer\"\nentry = \"shader.glsl\"\n",
        )
        .unwrap();
        fs::write(&shader_path, "void main() { frag_color = vec4(u_accent, 1.0); }\n").unwrap();

        let mut mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        let bad_p = mgr.plugins().iter().find(|p| p.id == "com.test.bad-vis").unwrap();
        assert!(matches!(bad_p.status, PluginStatus::Error(_)));

        let mut cfg = AppConfig::default();
        cfg.set_visualizer_plugin(Some("com.test.aurora".to_string()));
        let (vis_id, rev, src) = mgr
            .active_visualizer_for(cfg.plugins.active_visualizer_plugin_id.as_deref())
            .expect("active visualizer loaded");
        assert_eq!(vis_id, "com.test.aurora");
        assert_eq!(rev, 1);
        assert!(src.contains("u_accent"));

        // Hot-reload updates shader and increments revision; ReadError keeps previous shader
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&shader_path, "void main() { frag_color = vec4(u_bass, 0.0, 0.0, 1.0); }\n").unwrap();
        let mut stamp = None;
        let updated_src = poll_visualizer_file_change(&shader_path, &mut stamp)
            .expect("change detected")
            .expect("valid shader");
        let (tx, rx) = mpsc::channel();
        mgr.vis_hot_reload_rx = Some(rx);
        tx.send(VisualizerReloadEvent::Updated {
            plugin_id: "com.test.aurora".to_string(),
            shader: updated_src.clone(),
        })
        .unwrap();
        let res = mgr.poll(&mut cfg, None);
        assert!(res.visualizer_updated);
        let (_, rev2, src2) = mgr
            .active_visualizer_for(cfg.plugins.active_visualizer_plugin_id.as_deref())
            .unwrap();
        assert_eq!(rev2, 2);
        assert_eq!(src2, updated_src);

        let (tx_err, rx_err) = mpsc::channel();
        mgr.vis_hot_reload_rx = Some(rx_err);
        tx_err
            .send(VisualizerReloadEvent::ReadError {
                plugin_id: "com.test.aurora".to_string(),
                message: "empty shader".to_string(),
            })
            .unwrap();
        let err_res = mgr.poll(&mut cfg, None);
        assert!(!err_res.visualizer_updated);
        assert!(err_res
            .toast_message
            .as_deref()
            .is_some_and(|m| m.contains("kept previous shader")));
        let (_, _, kept_src) = mgr
            .active_visualizer_for(cfg.plugins.active_visualizer_plugin_id.as_deref())
            .unwrap();
        assert_eq!(kept_src, updated_src);

        // Disabling active visualizer plugin clears active_visualizer_plugin_id
        cfg.set_plugin_enabled("com.test.aurora", false);
        mgr.set_plugin_enabled("com.test.aurora", false);
        assert_eq!(cfg.plugins.active_visualizer_plugin_id, None);
        assert!(mgr
            .active_visualizer_for(cfg.plugins.active_visualizer_plugin_id.as_deref())
            .is_none());

        // Re-enabling and then deleting shader on disk falls back to None in poll()
        cfg.set_plugin_enabled("com.test.aurora", true);
        mgr.set_plugin_enabled("com.test.aurora", true);
        cfg.set_visualizer_plugin(Some("com.test.aurora".to_string()));
        fs::remove_file(&shader_path).unwrap();
        mgr.reload_sync(&cfg.plugins.disabled_plugin_ids);
        let (tx_rem, rx_rem) = mpsc::channel();
        mgr.vis_hot_reload_rx = Some(rx_rem);
        tx_rem
            .send(VisualizerReloadEvent::Removed {
                plugin_id: "com.test.aurora".to_string(),
            })
            .unwrap();
        let rem_res = mgr.poll(&mut cfg, None);
        assert!(rem_res.visualizer_updated);
        assert_eq!(cfg.plugins.active_visualizer_plugin_id, None);
    }

    #[test]
    fn test_dsp_trust_invalidation_hot_reload_and_cleanup() {
        let dir = TempDir::new().unwrap();

        // 1. Native DSP plugin with valid [permissions] native_code = true (refused until trusted, invalidated if bytes change)
        let native_dir = dir.path().join("native-dsp");
        fs::create_dir_all(&native_dir).unwrap();
        let dll_path = native_dir.join("test_dsp.dll");
        fs::write(&dll_path, b"not-a-real-pe-binary-v1").unwrap();
        fs::write(
            native_dir.join("plugin.toml"),
            "id = \"com.test.native-dsp\"\nname = \"Native\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"dsp\"\nentry = \"test_dsp.dll\"\n\n[permissions]\nnative_code = true\n",
        )
        .unwrap();

        // 2. Declarative DSP plugin
        let decl_dir = dir.path().join("warm-dsp");
        fs::create_dir_all(&decl_dir).unwrap();
        let dsp_toml_path = decl_dir.join("dsp.toml");
        fs::write(
            decl_dir.join("plugin.toml"),
            "id = \"com.test.warm-dsp\"\nname = \"Warm\"\nversion = \"1.0.0\"\napi_version = \"1\"\nkind = \"dsp\"\nentry = \"dsp.toml\"\n\n[settings.gain_db]\nlabel = \"Gain\"\ntype = \"number\"\ndefault = 0.0\nmin = -12.0\nmax = 6.0\n",
        )
        .unwrap();
        fs::write(
            &dsp_toml_path,
            "[[stage]]\nstage = \"gain\"\ngain_db = 0.0\nparam = \"gain_db\"\n",
        )
        .unwrap();

        let bridge = Arc::new(PluginDspBridge::new());
        let mut mgr = PluginManager::new(dir.path().to_path_buf(), &[]);
        mgr.attach_dsp_bridge(Arc::clone(&bridge));
        let mut cfg = AppConfig::default();

        // Native binary is NOT trusted yet -> refused & pruned without ever loading DLL
        cfg.set_dsp_plugin_active("com.test.native-dsp", true);
        let warn = mgr.sync_dsp_chain(&mut cfg);
        assert!(warn.is_some_and(|m| m.contains("untrusted")));
        assert!(!cfg.is_dsp_plugin_active("com.test.native-dsp"));

        // Trust hash then mutate binary bytes -> hash check rejects & prunes cleanly before LoadLibrary
        let sha1 = compute_file_sha256(&dll_path).unwrap();
        cfg.trust_native_plugin("com.test.native-dsp", &sha1);
        assert!(cfg.is_native_plugin_trusted("com.test.native-dsp", &sha1));
        fs::write(&dll_path, b"tampered-binary-v2").unwrap();
        cfg.set_dsp_plugin_active("com.test.native-dsp", true);
        let warn2 = mgr.sync_dsp_chain(&mut cfg);
        assert!(warn2.is_some_and(|m| m.contains("untrusted or changed")));
        assert!(!cfg.is_dsp_plugin_active("com.test.native-dsp"));

        // Activate declarative DSP, hot-reload valid edit, verify ParseError keeps valid chain
        cfg.set_dsp_plugin_active("com.test.warm-dsp", true);
        mgr.sync_dsp_chain(&mut cfg);
        assert!(bridge.should_process());

        let new_spec = crate::plugins::parse_declarative_dsp(
            "[[stage]]\nstage = \"stereo_width\"\nwidth = 1.4\n",
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        mgr.dsp_hot_reload_rx = Some(rx);
        tx.send(DspReloadEvent::Updated {
            plugin_id: "com.test.warm-dsp".to_string(),
            spec: new_spec.clone(),
        })
        .unwrap();
        let res = mgr.poll(&mut cfg, None);
        assert!(res
            .toast_message
            .as_deref()
            .is_some_and(|m| m.contains("Hot-reloaded DSP")));
        assert_eq!(
            mgr.plugins()
                .iter()
                .find(|p| p.id == "com.test.warm-dsp")
                .unwrap()
                .dsp_spec
                .as_ref(),
            Some(&new_spec)
        );

        let (tx_bad, rx_bad) = mpsc::channel();
        mgr.dsp_hot_reload_rx = Some(rx_bad);
        tx_bad
            .send(DspReloadEvent::ParseError {
                plugin_id: "com.test.warm-dsp".to_string(),
                message: "bad toml".to_string(),
            })
            .unwrap();
        let res_bad = mgr.poll(&mut cfg, None);
        assert!(res_bad
            .toast_message
            .as_deref()
            .is_some_and(|m| m.contains("kept previous chain")));
        assert_eq!(
            mgr.plugins()
                .iter()
                .find(|p| p.id == "com.test.warm-dsp")
                .unwrap()
                .dsp_spec
                .as_ref(),
            Some(&new_spec)
        );

        // Disabling active DSP removes it from active_dsp_plugin_ids
        cfg.set_plugin_enabled("com.test.warm-dsp", false);
        mgr.set_plugin_enabled("com.test.warm-dsp", false);
        assert!(!cfg.is_dsp_plugin_active("com.test.warm-dsp"));
    }
}
