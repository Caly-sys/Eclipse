#[cfg(test)]
use crate::plugins::host_api::HttpResponse;
use crate::plugins::discord_ipc::{DiscordActivity, DiscordIpcTransport};
use crate::plugins::host_api::{
    md5_hex, validate_http_url, HttpRequest, PluginHttpTransport, PluginLogBuffer,
    PluginLyricsResult, PluginMetadataPatch, PluginPresenceState, PluginTrackInfo, UreqTransport,
};
use mlua::{HookTriggers, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value, VmState};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(5);
pub const LUA_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct LuaExecutionContext {
    pub plugin_id: String,
    pub allowed_hosts: Vec<String>,
    pub allow_discord_rpc: bool,
    pub config_values: HashMap<String, String>,
    pub transport: Arc<dyn PluginHttpTransport>,
    pub discord_ipc: Option<Arc<Mutex<Box<dyn DiscordIpcTransport>>>>,
    pub logs: Arc<PluginLogBuffer>,
    pub timeout: Duration,
}

impl LuaExecutionContext {
    pub fn with_default_http(
        plugin_id: impl Into<String>,
        allowed_hosts: Vec<String>,
        config_values: HashMap<String, String>,
        logs: Arc<PluginLogBuffer>,
    ) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            allowed_hosts,
            allow_discord_rpc: false,
            config_values,
            transport: Arc::new(UreqTransport::new()),
            discord_ipc: None,
            logs,
            timeout: DEFAULT_HOOK_TIMEOUT,
        }
    }

    pub fn with_discord_rpc(
        mut self,
        allow: bool,
        ipc: Option<Arc<Mutex<Box<dyn DiscordIpcTransport>>>>,
    ) -> Self {
        self.allow_discord_rpc = allow;
        self.discord_ipc = ipc;
        self
    }
}

fn create_sandboxed_lua(ctx: &LuaExecutionContext) -> Result<Lua, String> {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8;
    let lua = Lua::new_with(libs, LuaOptions::default())
        .map_err(|e| format!("Failed to initialize Lua sandbox: {e}"))?;
    let _ = lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES);

    let globals = lua.globals();
    for forbidden in [
        "io",
        "os",
        "package",
        "debug",
        "dofile",
        "loadfile",
        "load",
        "collectgarbage",
        "require",
    ] {
        globals
            .set(forbidden, Value::Nil)
            .map_err(|e| format!("Failed to lock down Lua global '{forbidden}': {e}"))?;
    }

    let eclipse = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse table: {e}"))?;

    // eclipse.http.request({ method, url, headers, body })
    let http_tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse.http: {e}"))?;
    let allowed_hosts = ctx.allowed_hosts.clone();
    let transport = Arc::clone(&ctx.transport);
    let http_req_fn = lua
        .create_function(move |lua, req_tbl: Table| {
            let url: String = req_tbl.get("url")?;
            validate_http_url(&url, &allowed_hosts).map_err(mlua::Error::external)?;

            let method = req_tbl
                .get::<Option<String>>("method")?
                .unwrap_or_else(|| "GET".to_string());
            let body = req_tbl.get::<Option<String>>("body")?;
            let mut headers = Vec::new();
            if let Ok(Some(hdr_tbl)) = req_tbl.get::<Option<Table>>("headers") {
                for pair in hdr_tbl.pairs::<String, String>() {
                    let (k, v) = pair?;
                    headers.push((k, v));
                }
            }

            let resp = transport
                .send(&HttpRequest {
                    method,
                    url,
                    headers,
                    body,
                })
                .map_err(mlua::Error::external)?;

            let out = lua.create_table()?;
            out.set("status", resp.status)?;
            out.set("body", resp.body)?;
            let out_headers = lua.create_table()?;
            for (k, v) in resp.headers {
                out_headers.set(k, v)?;
            }
            out.set("headers", out_headers)?;
            Ok(out)
        })
        .map_err(|e| format!("Failed to create eclipse.http.request: {e}"))?;
    http_tbl
        .set("request", http_req_fn)
        .map_err(|e| format!("Failed to register eclipse.http.request: {e}"))?;
    eclipse
        .set("http", http_tbl)
        .map_err(|e| format!("Failed to register eclipse.http: {e}"))?;

    // eclipse.json.decode / eclipse.json.encode
    let json_tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse.json: {e}"))?;
    let json_decode = lua
        .create_function(|lua, raw: String| {
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(mlua::Error::external)?;
            lua.to_value(&val)
        })
        .map_err(|e| format!("Failed to create eclipse.json.decode: {e}"))?;
    let json_encode = lua
        .create_function(|lua, val: Value| {
            let json_val: serde_json::Value = lua.from_value(val)?;
            serde_json::to_string(&json_val).map_err(mlua::Error::external)
        })
        .map_err(|e| format!("Failed to create eclipse.json.encode: {e}"))?;
    json_tbl
        .set("decode", json_decode)
        .map_err(|e| format!("Failed to register eclipse.json.decode: {e}"))?;
    json_tbl
        .set("encode", json_encode)
        .map_err(|e| format!("Failed to register eclipse.json.encode: {e}"))?;
    eclipse
        .set("json", json_tbl)
        .map_err(|e| format!("Failed to register eclipse.json: {e}"))?;

    // eclipse.crypto.md5
    let crypto_tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse.crypto: {e}"))?;
    let md5_fn = lua
        .create_function(|_, raw: String| Ok(md5_hex(raw.as_bytes())))
        .map_err(|e| format!("Failed to create eclipse.crypto.md5: {e}"))?;
    crypto_tbl
        .set("md5", md5_fn)
        .map_err(|e| format!("Failed to register eclipse.crypto.md5: {e}"))?;
    eclipse
        .set("crypto", crypto_tbl)
        .map_err(|e| format!("Failed to register eclipse.crypto: {e}"))?;

    // eclipse.config.get
    let cfg_tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse.config: {e}"))?;
    let cfg_map = ctx.config_values.clone();
    let cfg_get = lua
        .create_function(move |_, key: String| Ok(cfg_map.get(&key).cloned()))
        .map_err(|e| format!("Failed to create eclipse.config.get: {e}"))?;
    cfg_tbl
        .set("get", cfg_get)
        .map_err(|e| format!("Failed to register eclipse.config.get: {e}"))?;
    eclipse
        .set("config", cfg_tbl)
        .map_err(|e| format!("Failed to register eclipse.config: {e}"))?;

    // eclipse.log(level, msg)
    let logs = Arc::clone(&ctx.logs);
    let log_fn = lua
        .create_function(move |_, (level, msg): (String, String)| {
            logs.push(&level, msg);
            Ok(())
        })
        .map_err(|e| format!("Failed to create eclipse.log: {e}"))?;
    eclipse
        .set("log", log_fn)
        .map_err(|e| format!("Failed to register eclipse.log: {e}"))?;

    // eclipse.discord.{connect, set_activity, clear_activity}
    let discord_tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build eclipse.discord: {e}"))?;

    let check_discord_perm = |allow: bool| -> Result<(), mlua::Error> {
        if allow {
            Ok(())
        } else {
            Err(mlua::Error::external(
                "Permission denied: plugin requires [permissions] discord_rpc = true",
            ))
        }
    };

    let allow = ctx.allow_discord_rpc;
    let ipc_conn = ctx.discord_ipc.clone();
    let discord_connect = lua
        .create_function(move |_, client_id: String| {
            check_discord_perm(allow)?;
            let Some(ref ipc) = ipc_conn else {
                return Ok(false);
            };
            let mut guard = ipc
                .lock()
                .map_err(|_| mlua::Error::external("Discord IPC transport lock poisoned"))?;
            guard.connect(&client_id).map_err(mlua::Error::external)
        })
        .map_err(|e| format!("Failed to create eclipse.discord.connect: {e}"))?;

    let allow = ctx.allow_discord_rpc;
    let ipc_set = ctx.discord_ipc.clone();
    let discord_set = lua
        .create_function(move |_, tbl: Table| {
            check_discord_perm(allow)?;
            let Some(ref ipc) = ipc_set else {
                return Ok(());
            };
            let act = DiscordActivity {
                details: clean_opt_string(&tbl, "details").map_err(mlua::Error::external)?,
                state: clean_opt_string(&tbl, "state").map_err(mlua::Error::external)?,
                large_image: clean_opt_string(&tbl, "large_image").map_err(mlua::Error::external)?,
                large_text: clean_opt_string(&tbl, "large_text").map_err(mlua::Error::external)?,
                small_image: clean_opt_string(&tbl, "small_image").map_err(mlua::Error::external)?,
                small_text: clean_opt_string(&tbl, "small_text").map_err(mlua::Error::external)?,
                start_timestamp: tbl.get::<Option<i64>>("start_timestamp")?,
                end_timestamp: tbl.get::<Option<i64>>("end_timestamp")?,
            };
            let mut guard = ipc
                .lock()
                .map_err(|_| mlua::Error::external("Discord IPC transport lock poisoned"))?;
            guard.set_activity(&act).map_err(mlua::Error::external)
        })
        .map_err(|e| format!("Failed to create eclipse.discord.set_activity: {e}"))?;

    let allow = ctx.allow_discord_rpc;
    let ipc_clr = ctx.discord_ipc.clone();
    let discord_clear = lua
        .create_function(move |_, ()| {
            check_discord_perm(allow)?;
            let Some(ref ipc) = ipc_clr else {
                return Ok(());
            };
            let mut guard = ipc
                .lock()
                .map_err(|_| mlua::Error::external("Discord IPC transport lock poisoned"))?;
            guard.clear_activity().map_err(mlua::Error::external)
        })
        .map_err(|e| format!("Failed to create eclipse.discord.clear_activity: {e}"))?;

    discord_tbl
        .set("connect", discord_connect)
        .and_then(|_| discord_tbl.set("set_activity", discord_set))
        .and_then(|_| discord_tbl.set("clear_activity", discord_clear))
        .map_err(|e| format!("Failed to populate eclipse.discord: {e}"))?;
    eclipse
        .set("discord", discord_tbl)
        .map_err(|e| format!("Failed to register eclipse.discord: {e}"))?;

    globals
        .set("eclipse", eclipse)
        .map_err(|e| format!("Failed to register eclipse global: {e}"))?;

    let started = Instant::now();
    let timeout = ctx.timeout;
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(10_000),
        move |_lua, _debug| {
            if started.elapsed() > timeout {
                Err(mlua::Error::RuntimeError(format!(
                    "Plugin execution timed out after {} ms",
                    timeout.as_millis()
                )))
            } else {
                Ok(VmState::Continue)
            }
        },
    );

    Ok(lua)
}

fn track_to_lua_table(lua: &Lua, track: &PluginTrackInfo) -> Result<Table, String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build track table: {e}"))?;
    tbl.set("title", track.title.as_str())
        .and_then(|_| tbl.set("artist", track.artist.as_str()))
        .and_then(|_| tbl.set("album", track.album.as_str()))
        .and_then(|_| tbl.set("duration_secs", track.duration_secs))
        .and_then(|_| tbl.set("filename", track.filename.as_str()))
        .and_then(|_| tbl.set("timestamp", ts))
        .map_err(|e| format!("Failed to populate track table: {e}"))?;
    Ok(tbl)
}

fn load_plugin_script(lua: &Lua, script: &str, plugin_id: &str) -> Result<(), String> {
    lua.load(script)
        .set_name(plugin_id)
        .exec()
        .map_err(|e| format!("Lua runtime error: {e}"))
}

fn clean_opt_string(tbl: &Table, key: &str) -> Result<Option<String>, String> {
    let v: Option<String> = tbl
        .get(key)
        .map_err(|e| format!("Invalid '{key}' field in plugin return table: {e}"))?;
    Ok(v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

/// Validates syntax and top-level execution of a Lua plugin during discovery.
pub fn validate_lua_plugin_script(script: &str, ctx: &LuaExecutionContext) -> Result<(), String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)
}

/// Executes `fetch_lyrics(track)` in an isolated sandboxed VM.
pub fn run_fetch_lyrics(
    script: &str,
    track: &PluginTrackInfo,
    ctx: &LuaExecutionContext,
) -> Result<Option<PluginLyricsResult>, String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)?;
    let func: Option<mlua::Function> = lua
        .globals()
        .get("fetch_lyrics")
        .map_err(|e| format!("Invalid fetch_lyrics global: {e}"))?;
    let Some(func) = func else {
        return Err("Lyrics plugin does not define global function 'fetch_lyrics(track)'".to_string());
    };
    let track_tbl = track_to_lua_table(&lua, track)?;
    let ret: Value = func
        .call(track_tbl)
        .map_err(|e| format!("fetch_lyrics failed: {e}"))?;

    match ret {
        Value::Nil => Ok(None),
        Value::Table(tbl) => {
            let synced_lrc = clean_opt_string(&tbl, "synced_lrc")?;
            let plain = clean_opt_string(&tbl, "plain")?;
            let source = clean_opt_string(&tbl, "source")?;
            if synced_lrc.is_none() && plain.is_none() {
                Ok(None)
            } else {
                Ok(Some(PluginLyricsResult {
                    synced_lrc,
                    plain,
                    source,
                }))
            }
        }
        other => Err(format!(
            "fetch_lyrics must return nil or a table, got {}",
            other.type_name()
        )),
    }
}

/// Executes an optional playback hook (`on_track_start` or `on_scrobble`).
pub fn run_playback_hook(
    script: &str,
    hook_name: &str,
    track: &PluginTrackInfo,
    ctx: &LuaExecutionContext,
) -> Result<(), String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)?;
    let func: Option<mlua::Function> = lua
        .globals()
        .get(hook_name)
        .map_err(|e| format!("Invalid hook '{hook_name}': {e}"))?;
    let Some(func) = func else {
        return Ok(());
    };
    let track_tbl = track_to_lua_table(&lua, track)?;
    func.call::<()>(track_tbl)
        .map_err(|e| format!("{hook_name} failed: {e}"))
}

/// Executes `identify_track(track)` in an isolated sandboxed VM.
pub fn run_identify_track(
    script: &str,
    track: &PluginTrackInfo,
    ctx: &LuaExecutionContext,
) -> Result<Option<PluginMetadataPatch>, String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)?;
    let func: Option<mlua::Function> = lua
        .globals()
        .get("identify_track")
        .map_err(|e| format!("Invalid identify_track global: {e}"))?;
    let Some(func) = func else {
        return Err("Metadata plugin does not define global function 'identify_track(track)'".to_string());
    };
    let track_tbl = track_to_lua_table(&lua, track)?;
    let ret: Value = func
        .call(track_tbl)
        .map_err(|e| format!("identify_track failed: {e}"))?;

    match ret {
        Value::Nil => Ok(None),
        Value::Table(tbl) => {
            let title = clean_opt_string(&tbl, "title")?;
            let artist = clean_opt_string(&tbl, "artist")?;
            let album = clean_opt_string(&tbl, "album")?;
            let year: Option<u32> = tbl
                .get::<Option<i64>>("year")
                .map_err(|e| format!("Invalid 'year' field: {e}"))?
                .and_then(|y| u32::try_from(y).ok())
                .filter(|&y| y > 0);
            let track_number: Option<u32> = tbl
                .get::<Option<i64>>("track_number")
                .map_err(|e| format!("Invalid 'track_number' field: {e}"))?
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0);
            let cover_url = clean_opt_string(&tbl, "cover_url")?;
            let confidence: Option<f32> = tbl
                .get::<Option<f64>>("confidence")
                .map_err(|e| format!("Invalid 'confidence' field: {e}"))?
                .map(|c| c as f32);

            if title.is_none()
                && artist.is_none()
                && album.is_none()
                && year.is_none()
                && track_number.is_none()
                && cover_url.is_none()
            {
                Ok(None)
            } else {
                Ok(Some(PluginMetadataPatch {
                    title,
                    artist,
                    album,
                    year,
                    track_number,
                    cover_url,
                    confidence,
                }))
            }
        }
        other => Err(format!(
            "identify_track must return nil or a table, got {}",
            other.type_name()
        )),
    }
}

/// Executes optional `on_presence_update(state)` in an isolated sandboxed VM.
pub fn run_presence_update(
    script: &str,
    state: &PluginPresenceState,
    ctx: &LuaExecutionContext,
) -> Result<(), String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)?;
    let func: Option<mlua::Function> = lua
        .globals()
        .get("on_presence_update")
        .map_err(|e| format!("Invalid on_presence_update global: {e}"))?;
    let Some(func) = func else {
        return Ok(());
    };
    let tbl = lua
        .create_table()
        .map_err(|e| format!("Failed to build presence table: {e}"))?;
    tbl.set("title", state.title.as_str())
        .and_then(|_| tbl.set("artist", state.artist.as_str()))
        .and_then(|_| tbl.set("album", state.album.as_str()))
        .and_then(|_| tbl.set("duration_secs", state.duration_secs))
        .and_then(|_| tbl.set("position_secs", state.position_secs))
        .and_then(|_| tbl.set("is_playing", state.is_playing))
        .and_then(|_| tbl.set("source", state.source.as_str()))
        .and_then(|_| tbl.set("now_secs", state.now_secs))
        .map_err(|e| format!("Failed to populate presence table: {e}"))?;
    func.call::<()>(tbl)
        .map_err(|e| format!("on_presence_update failed: {e}"))
}

/// Executes optional `on_presence_clear()` in an isolated sandboxed VM.
pub fn run_presence_clear(script: &str, ctx: &LuaExecutionContext) -> Result<(), String> {
    let lua = create_sandboxed_lua(ctx)?;
    load_plugin_script(&lua, script, &ctx.plugin_id)?;
    let func: Option<mlua::Function> = lua
        .globals()
        .get("on_presence_clear")
        .map_err(|e| format!("Invalid on_presence_clear global: {e}"))?;
    let Some(func) = func else {
        return Ok(());
    };
    func.call::<()>(())
        .map_err(|e| format!("on_presence_clear failed: {e}"))
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use std::sync::Mutex;

    type MockResponder = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, String> + Send + Sync>;

    pub struct MockHttpTransport {
        pub requests: Mutex<Vec<HttpRequest>>,
        pub responder: MockResponder,
    }

    impl MockHttpTransport {
        pub fn new(
            responder: impl Fn(&HttpRequest) -> Result<HttpResponse, String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responder: Box::new(responder),
            }
        }
    }

    impl PluginHttpTransport for MockHttpTransport {
        fn send(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(req.clone());
            (self.responder)(req)
        }

        fn fetch_bytes(&self, _url: &str) -> Result<Vec<u8>, String> {
            Ok(vec![0x89, 0x50, 0x4E, 0x47])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::MockHttpTransport;
    use super::*;

    fn sample_track() -> PluginTrackInfo {
        PluginTrackInfo {
            title: "Creep".to_string(),
            artist: "Radiohead".to_string(),
            album: "Pablo Honey".to_string(),
            duration_secs: 238.0,
            filename: "creep.flac".to_string(),
        }
    }

    fn test_ctx(
        allowed_hosts: Vec<String>,
        config_values: HashMap<String, String>,
        transport: Arc<dyn PluginHttpTransport>,
        timeout: Duration,
    ) -> LuaExecutionContext {
        LuaExecutionContext {
            plugin_id: "test.plugin".to_string(),
            allowed_hosts,
            allow_discord_rpc: false,
            config_values,
            transport,
            discord_ipc: None,
            logs: Arc::new(PluginLogBuffer::new()),
            timeout,
        }
    }

    #[derive(Default)]
    struct MockDiscordState {
        connects: Vec<String>,
        activities: Vec<DiscordActivity>,
        clears: usize,
        disconnects: usize,
    }

    struct MockDiscordIpcTransport {
        state: Arc<Mutex<MockDiscordState>>,
    }

    impl MockDiscordIpcTransport {
        fn new() -> (Self, Arc<Mutex<MockDiscordState>>) {
            let state = Arc::new(Mutex::new(MockDiscordState::default()));
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
            )
        }
    }

    impl DiscordIpcTransport for MockDiscordIpcTransport {
        fn connect(&mut self, client_id: &str) -> Result<bool, String> {
            self.state.lock().unwrap().connects.push(client_id.to_string());
            Ok(true)
        }

        fn set_activity(&mut self, activity: &DiscordActivity) -> Result<(), String> {
            self.state.lock().unwrap().activities.push(activity.clone());
            Ok(())
        }

        fn clear_activity(&mut self) -> Result<(), String> {
            self.state.lock().unwrap().clears += 1;
            Ok(())
        }

        fn disconnect(&mut self) {
            self.state.lock().unwrap().disconnects += 1;
        }
    }

    #[test]
    fn test_sandbox_strips_dangerous_globals_and_blocks_http_bypass() {
        let transport = Arc::new(MockHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 200,
                body: "{}".to_string(),
                headers: Vec::new(),
            })
        }));

        for dangerous in [
            "function fetch_lyrics(t) return io.open('secret.txt', 'r') end",
            "function fetch_lyrics(t) return os.execute('echo pwned') end",
            "function fetch_lyrics(t) return require('os') end",
            "function fetch_lyrics(t) return dofile('evil.lua') end",
        ] {
            let ctx = test_ctx(vec![], HashMap::new(), transport.clone(), DEFAULT_HOOK_TIMEOUT);
            assert!(
                run_fetch_lyrics(dangerous, &sample_track(), &ctx).is_err(),
                "Sandbox must reject: {dangerous}"
            );
        }

        for blocked_url in [
            "https://unlisted.example.com/api",
            "http://api.lyrics.ovh/v1/a/b",
            "https://127.0.0.1/secret",
        ] {
            let script = format!(
                "function fetch_lyrics(t) return eclipse.http.request({{ url = '{blocked_url}' }}) end"
            );
            let ctx = test_ctx(
                vec!["api.lyrics.ovh".to_string(), "127.0.0.1".to_string()],
                HashMap::new(),
                transport.clone(),
                DEFAULT_HOOK_TIMEOUT,
            );
            assert!(
                run_fetch_lyrics(&script, &sample_track(), &ctx).is_err(),
                "Allowlist must block: {blocked_url}"
            );
        }
    }

    #[test]
    fn test_timeout_guard_aborts_infinite_loop_cleanly() {
        let transport = Arc::new(MockHttpTransport::new(|_| unreachable!()));
        let ctx = test_ctx(vec![], HashMap::new(), transport, Duration::from_millis(50));
        let start = Instant::now();
        let err = run_fetch_lyrics(
            "function fetch_lyrics(t) while true do end end",
            &sample_track(),
            &ctx,
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn test_mocked_fetch_lyrics_and_config_get() {
        let transport = Arc::new(MockHttpTransport::new(|req| {
            assert_eq!(req.url, "https://api.example.com/lyrics");
            Ok(HttpResponse {
                status: 200,
                body: r#"{"synced":"[00:12.00]Hello from Lua","source":"ExampleLRC"}"#
                    .to_string(),
                headers: Vec::new(),
            })
        }));

        let mut cfg = HashMap::new();
        cfg.insert("api_token".to_string(), "tok_999".to_string());
        let ctx = test_ctx(
            vec!["api.example.com".to_string()],
            cfg,
            transport.clone(),
            DEFAULT_HOOK_TIMEOUT,
        );

        let script = r#"
function fetch_lyrics(track)
    local tok = eclipse.config.get("api_token")
    if tok ~= "tok_999" then error("missing config token") end
    local resp = eclipse.http.request({ method = "GET", url = "https://api.example.com/lyrics" })
    local data = eclipse.json.decode(resp.body)
    eclipse.log("info", "fetched lyrics for " .. track.title)
    return { synced_lrc = data.synced, source = data.source }
end
"#;
        let res = run_fetch_lyrics(script, &sample_track(), &ctx)
            .expect("hook ok")
            .expect("lyrics returned");
        assert_eq!(res.synced_lrc.as_deref(), Some("[00:12.00]Hello from Lua"));
        assert_eq!(res.source.as_deref(), Some("ExampleLRC"));
        assert_eq!(ctx.logs.snapshot().len(), 1);
    }

    #[test]
    fn test_reference_plugins_with_mocked_http() {
        // 1. Last.fm Scrobbler signs parameters with eclipse.crypto.md5
        let lastfm_script = include_str!("../../examples/plugins/lastfm-scrobbler/main.lua");
        let lastfm_transport = Arc::new(MockHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 200,
                body: r#"{"scrobbles":{"@attr":{"accepted":1}}}"#.to_string(),
                headers: Vec::new(),
            })
        }));
        let mut lfm_cfg = HashMap::new();
        lfm_cfg.insert("api_key".to_string(), "KEY1".to_string());
        lfm_cfg.insert("api_secret".to_string(), "SEC1".to_string());
        lfm_cfg.insert("session_key".to_string(), "SK1".to_string());
        let lfm_ctx = test_ctx(
            vec!["ws.audioscrobbler.com".to_string()],
            lfm_cfg,
            lastfm_transport.clone(),
            DEFAULT_HOOK_TIMEOUT,
        );
        run_playback_hook(lastfm_script, "on_scrobble", &sample_track(), &lfm_ctx)
            .expect("lastfm scrobble ok");
        let sent = lastfm_transport.requests.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].method, "POST");
        let body = sent[0].body.as_deref().unwrap();
        assert!(body.contains("method=track.scrobble"));
        assert!(body.contains("api_sig="));

        // 2. MusicBrainz Tagger parses WS/2 JSON without inventing missing track_number
        let mb_script = include_str!("../../examples/plugins/musicbrainz-tagger/main.lua");
        let mb_transport = Arc::new(MockHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 200,
                body: r#"{
                    "recordings": [{
                        "title": "Creep",
                        "score": 98,
                        "artist-credit": [{"name": "Radiohead"}],
                        "releases": [{
                            "id": "11111111-2222-3333-4444-555555555555",
                            "title": "Pablo Honey",
                            "date": "1993-02-22"
                        }]
                    }]
                }"#
                .to_string(),
                headers: Vec::new(),
            })
        }));
        let mb_ctx = test_ctx(
            vec!["musicbrainz.org".to_string(), "coverartarchive.org".to_string()],
            HashMap::new(),
            mb_transport,
            DEFAULT_HOOK_TIMEOUT,
        );
        let patch = run_identify_track(mb_script, &sample_track(), &mb_ctx)
            .expect("musicbrainz hook ok")
            .expect("patch returned");
        assert_eq!(patch.title.as_deref(), Some("Creep"));
        assert_eq!(patch.artist.as_deref(), Some("Radiohead"));
        assert_eq!(patch.album.as_deref(), Some("Pablo Honey"));
        assert_eq!(patch.year, Some(1993));
        assert_eq!(patch.track_number, None);
        assert_eq!(
            patch.cover_url.as_deref(),
            Some("https://coverartarchive.org/release/11111111-2222-3333-4444-555555555555/front-500")
        );

        // 3. Lyrics template validates cleanly
        let lyr_script = include_str!("../../examples/plugins/lyrics-template/main.lua");
        let lyr_transport = Arc::new(MockHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 200,
                body: r#"{"lyrics":"When you were here before"}"#.to_string(),
                headers: Vec::new(),
            })
        }));
        let lyr_ctx = test_ctx(
            vec!["api.lyrics.ovh".to_string()],
            HashMap::new(),
            lyr_transport,
            DEFAULT_HOOK_TIMEOUT,
        );
        let lyr = run_fetch_lyrics(lyr_script, &sample_track(), &lyr_ctx)
            .expect("lyrics template ok")
            .expect("lyrics returned");
        assert_eq!(lyr.plain.as_deref(), Some("When you were here before"));
        assert_eq!(lyr.source.as_deref(), Some("lyrics.ovh"));
    }

    #[test]
    fn test_discord_rpc_permission_gate_and_reference_plugin() {
        let transport = Arc::new(MockHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 200,
                body: "{}".to_string(),
                headers: Vec::new(),
            })
        }));

        // 1. Without [permissions].discord_rpc = true, all eclipse.discord calls fail cleanly
        let (mock_denied, denied_state) = MockDiscordIpcTransport::new();
        let denied_ipc: Arc<Mutex<Box<dyn DiscordIpcTransport>>> =
            Arc::new(Mutex::new(Box::new(mock_denied)));
        let denied_ctx = test_ctx(vec![], HashMap::new(), transport.clone(), DEFAULT_HOOK_TIMEOUT)
            .with_discord_rpc(false, Some(denied_ipc));

        let unpriv_script = r#"
            function on_presence_update(state)
                eclipse.discord.connect("123456")
            end
            function on_presence_clear()
                eclipse.discord.clear_activity()
            end
        "#;
        let sample_state = PluginPresenceState {
            title: "Veridis Quo".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: 345,
            position_secs: 30,
            is_playing: true,
            source: "local".to_string(),
            now_secs: 1_700_000_000,
        };
        let err = run_presence_update(unpriv_script, &sample_state, &denied_ctx).unwrap_err();
        assert!(err.contains("Permission denied"));
        let clear_err = run_presence_clear(unpriv_script, &denied_ctx).unwrap_err();
        assert!(clear_err.contains("Permission denied"));
        assert!(denied_state.lock().unwrap().connects.is_empty());

        // 2. Reference examples/plugins/discord-rpc/main.lua with permission enabled
        let rpc_script = include_str!("../../examples/plugins/discord-rpc/main.lua");
        let (mock_ok, ok_state) = MockDiscordIpcTransport::new();
        let ok_ipc: Arc<Mutex<Box<dyn DiscordIpcTransport>>> =
            Arc::new(Mutex::new(Box::new(mock_ok)));

        let mut cfg = HashMap::new();
        cfg.insert("client_id".to_string(), "1122334455".to_string());
        cfg.insert("show_timestamps".to_string(), "true".to_string());
        cfg.insert("clear_on_pause".to_string(), "true".to_string());
        let ok_ctx = test_ctx(vec![], cfg.clone(), transport.clone(), DEFAULT_HOOK_TIMEOUT)
            .with_discord_rpc(true, Some(Arc::clone(&ok_ipc)));

        run_presence_update(rpc_script, &sample_state, &ok_ctx).expect("presence update ok");
        {
            let guard = ok_state.lock().unwrap();
            assert_eq!(guard.connects, vec!["1122334455"]);
            assert_eq!(guard.activities.len(), 1);
            assert_eq!(guard.activities[0].details.as_deref(), Some("Veridis Quo"));
            assert_eq!(
                guard.activities[0].state.as_deref(),
                Some("Daft Punk - Discovery")
            );
            assert_eq!(guard.activities[0].start_timestamp, Some(1_700_000_000 - 30));
            assert_eq!(
                guard.activities[0].end_timestamp,
                Some(1_700_000_000 - 30 + 345)
            );
        }

        // Paused with clear_on_pause = "true" invokes clear_activity
        let mut paused_state = sample_state.clone();
        paused_state.is_playing = false;
        run_presence_update(rpc_script, &paused_state, &ok_ctx).expect("paused clear ok");
        assert_eq!(ok_state.lock().unwrap().clears, 1);

        // Paused with clear_on_pause = "false" keeps activity with "(Paused)"
        cfg.insert("clear_on_pause".to_string(), "false".to_string());
        let paused_ctx = test_ctx(vec![], cfg, transport, DEFAULT_HOOK_TIMEOUT)
            .with_discord_rpc(true, Some(ok_ipc));
        run_presence_update(rpc_script, &paused_state, &paused_ctx).expect("paused update ok");
        {
            let guard = ok_state.lock().unwrap();
            assert_eq!(guard.activities.len(), 2);
            assert_eq!(
                guard.activities[1].state.as_deref(),
                Some("Daft Punk - Discovery (Paused)")
            );
            assert_eq!(guard.activities[1].start_timestamp, None);
        }

        // Explicit on_presence_clear clears activity
        run_presence_clear(rpc_script, &paused_ctx).expect("presence clear ok");
        assert_eq!(ok_state.lock().unwrap().clears, 2);
    }
}
