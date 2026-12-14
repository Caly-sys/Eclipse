use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

/// Current plugin API version supported by Eclipse Wave 1.
pub const SUPPORTED_API_VERSION: &str = "1";

/// Supported and forward-compatible plugin types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginKind {
    Theme,
    Lua,
    Visualizer,
    Dsp,
    Unknown(String),
}

impl PluginKind {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Missing required manifest field 'kind'".to_string());
        }
        if trimmed.eq_ignore_ascii_case("theme") {
            Ok(Self::Theme)
        } else if trimmed.eq_ignore_ascii_case("lua") {
            Ok(Self::Lua)
        } else if trimmed.eq_ignore_ascii_case("visualizer") {
            Ok(Self::Visualizer)
        } else if trimmed.eq_ignore_ascii_case("dsp") {
            Ok(Self::Dsp)
        } else {
            Ok(Self::Unknown(trimmed.to_string()))
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Theme => "THEME".to_string(),
            Self::Lua => "LUA".to_string(),
            Self::Visualizer => "VISUALIZER".to_string(),
            Self::Dsp => "DSP".to_string(),
            Self::Unknown(other) => other.to_ascii_uppercase(),
        }
    }

    pub fn is_supported(&self) -> bool {
        matches!(
            self,
            Self::Theme | Self::Lua | Self::Visualizer | Self::Dsp
        )
    }
}

/// Runtime status of a discovered plugin folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStatus {
    Loaded,
    Disabled,
    Unsupported(String),
    Error(String),
}

impl PluginStatus {
    pub fn error_message(&self) -> Option<&str> {
        match self {
            Self::Error(msg) | Self::Unsupported(msg) => Some(msg.as_str()),
            Self::Loaded | Self::Disabled => None,
        }
    }
}

/// Parsed `[permissions]` manifest rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPermissions {
    pub http_hosts: Vec<String>,
    pub discord_rpc: bool,
    pub native_code: bool,
}

/// Supported UI field types for `[settings.<key>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginSettingType {
    String,
    Secret,
    Bool,
    Number,
}

impl PluginSettingType {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "string" => Ok(Self::String),
            "secret" => Ok(Self::Secret),
            "bool" | "boolean" => Ok(Self::Bool),
            "number" | "float" | "int" | "integer" => Ok(Self::Number),
            other => Err(format!("Unsupported plugin setting type '{other}'")),
        }
    }
}

/// Schema entry parsed from `[settings.<key>]` in `plugin.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginSettingSchema {
    pub key: String,
    pub label: String,
    pub value_type: PluginSettingType,
    pub default: Option<String>,
    pub description: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

pub fn is_native_dsp_entry(entry: &str) -> bool {
    let lower = entry.trim().to_ascii_lowercase();
    lower.ends_with(".dll") || lower.ends_with(".so") || lower.ends_with(".dylib")
}

pub fn is_declarative_dsp_entry(entry: &str) -> bool {
    entry.trim().to_ascii_lowercase().ends_with(".toml")
}

/// Validated `plugin.toml` manifest (with Wave 2 permissions & setting schemas).
#[derive(Debug, Clone)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub kind: PluginKind,
    pub entry: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub capabilities: Vec<String>,
    pub permissions: Option<toml::Table>,
    pub settings: Option<toml::Table>,
    pub parsed_permissions: PluginPermissions,
    pub setting_schemas: Vec<PluginSettingSchema>,
}

#[derive(Debug, Deserialize)]
struct RawPluginManifest {
    id: String,
    name: String,
    version: String,
    api_version: String,
    kind: String,
    entry: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    permissions: Option<toml::Table>,
    #[serde(default)]
    settings: Option<toml::Table>,
}

fn validate_plugin_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err("Missing required manifest field 'id'".to_string());
    }
    if id.starts_with('.') || id.ends_with('.') || id.contains("..") {
        return Err(format!("Invalid plugin id '{id}'"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "Plugin id '{id}' must contain only ASCII letters, digits, '.', '_', or '-'"
        ));
    }
    Ok(id.to_string())
}

fn non_empty_field(value: &str, field: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(format!("Missing required manifest field '{field}'"))
    } else {
        Ok(trimmed.to_string())
    }
}

fn parse_permissions(table: Option<&toml::Table>) -> Result<PluginPermissions, String> {
    let Some(tbl) = table else {
        return Ok(PluginPermissions::default());
    };
    let mut http_hosts = Vec::new();
    if let Some(val) = tbl.get("http_hosts") {
        let arr = val
            .as_array()
            .ok_or_else(|| "'[permissions].http_hosts' must be an array of hostnames".to_string())?;
        for item in arr {
            let host = item
                .as_str()
                .ok_or_else(|| "'[permissions].http_hosts' entries must be strings".to_string())?
                .trim()
                .to_ascii_lowercase();
            if !host.is_empty() {
                http_hosts.push(host);
            }
        }
    }
    let mut discord_rpc = false;
    if let Some(val) = tbl.get("discord_rpc") {
        discord_rpc = val
            .as_bool()
            .ok_or_else(|| "'[permissions].discord_rpc' must be a boolean".to_string())?;
    }
    let mut native_code = false;
    if let Some(val) = tbl.get("native_code") {
        native_code = val
            .as_bool()
            .ok_or_else(|| "'[permissions].native_code' must be a boolean".to_string())?;
    }
    Ok(PluginPermissions {
        http_hosts,
        discord_rpc,
        native_code,
    })
}

fn format_default_value(val: &toml::Value) -> Result<String, String> {
    match val {
        toml::Value::String(s) => Ok(s.clone()),
        toml::Value::Boolean(b) => Ok(b.to_string()),
        toml::Value::Integer(i) => Ok(i.to_string()),
        toml::Value::Float(f) => Ok(f.to_string()),
        _ => Err("Setting 'default' must be a string, bool, or number".to_string()),
    }
}

fn parse_setting_schemas(table: Option<&toml::Table>) -> Result<Vec<PluginSettingSchema>, String> {
    let Some(tbl) = table else {
        return Ok(Vec::new());
    };
    let mut schemas = Vec::new();
    for (key, val) in tbl {
        // Wave 1 manifests could place scalar placeholders in [settings]; skip non-table entries cleanly
        let Some(sub) = val.as_table() else {
            continue;
        };
        let label = sub
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(key.as_str())
            .to_string();
        let raw_type = sub
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("string");
        let value_type = PluginSettingType::parse(raw_type)?;
        let default = match sub.get("default") {
            Some(v) => Some(format_default_value(v)?),
            None => None,
        };
        let description = sub
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let min = match sub.get("min") {
            Some(v) => Some(
                parse_toml_f64(v)
                    .ok_or_else(|| format!("Setting '{key}.min' must be a finite number"))?,
            ),
            None => None,
        };
        let max = match sub.get("max") {
            Some(v) => Some(
                parse_toml_f64(v)
                    .ok_or_else(|| format!("Setting '{key}.max' must be a finite number"))?,
            ),
            None => None,
        };
        let step = match sub.get("step") {
            Some(v) => {
                let s = parse_toml_f64(v)
                    .ok_or_else(|| format!("Setting '{key}.step' must be a positive number"))?;
                if s <= 0.0 {
                    return Err(format!("Setting '{key}.step' must be > 0"));
                }
                Some(s)
            }
            None => None,
        };
        if let (Some(lo), Some(hi)) = (min, max) {
            if lo >= hi {
                return Err(format!("Setting '{key}.min' must be < '{key}.max'"));
            }
        }

        schemas.push(PluginSettingSchema {
            key: key.clone(),
            label,
            value_type,
            default,
            description,
            min,
            max,
            step,
        });
    }
    Ok(schemas)
}

fn parse_toml_f64(val: &toml::Value) -> Option<f64> {
    let n = match val {
        toml::Value::Float(f) => *f,
        toml::Value::Integer(i) => *i as f64,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// Parses and validates a `plugin.toml` manifest string without panicking.
pub fn parse_manifest(toml_str: &str) -> Result<PluginManifest, String> {
    let raw: RawPluginManifest =
        toml::from_str(toml_str).map_err(|e| format!("Invalid plugin.toml: {e}"))?;

    let id = validate_plugin_id(&raw.id)?;
    let name = non_empty_field(&raw.name, "name")?;
    let version = non_empty_field(&raw.version, "version")?;
    let api_version = non_empty_field(&raw.api_version, "api_version")?;
    if api_version != SUPPORTED_API_VERSION {
        return Err(format!(
            "Unsupported api_version '{api_version}' (expected '{SUPPORTED_API_VERSION}')"
        ));
    }
    let kind = PluginKind::parse(&raw.kind)?;
    let entry = non_empty_field(&raw.entry, "entry")?;
    let parsed_permissions = parse_permissions(raw.permissions.as_ref())?;
    let setting_schemas = parse_setting_schemas(raw.settings.as_ref())?;

    if kind == PluginKind::Dsp {
        if !is_declarative_dsp_entry(&entry) && !is_native_dsp_entry(&entry) {
            return Err(format!(
                "DSP entry '{entry}' must be a declarative .toml file or native .dll/.so/.dylib library"
            ));
        }
        if is_native_dsp_entry(&entry) && !parsed_permissions.native_code {
            return Err(
                "Native DSP plugins require [permissions] native_code = true in plugin.toml"
                    .to_string(),
            );
        }
    }

    let author = raw
        .author
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let description = raw
        .description
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(PluginManifest {
        id,
        name,
        version,
        api_version,
        kind,
        entry,
        author,
        description,
        capabilities: raw.capabilities,
        permissions: raw.permissions,
        settings: raw.settings,
        parsed_permissions,
        setting_schemas,
    })
}

/// Resolves `entry` strictly inside `plugin_dir`, rejecting path traversal and missing files.
pub fn resolve_safe_entry_path(plugin_dir: &Path, entry: &str) -> Result<PathBuf, String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Err("Entry path cannot be empty".to_string());
    }

    let rel = Path::new(trimmed);
    if rel.is_absolute() {
        return Err(format!("Entry path '{trimmed}' must be relative"));
    }

    for comp in rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "Entry path '{trimmed}' escapes the plugin directory"
                ));
            }
        }
    }

    let joined = plugin_dir.join(rel);
    if !joined.is_file() {
        return Err(format!("Entry file '{trimmed}' does not exist"));
    }

    let canon_dir = plugin_dir
        .canonicalize()
        .map_err(|e| format!("Failed to resolve plugin directory: {e}"))?;
    let canon_entry = joined
        .canonicalize()
        .map_err(|e| format!("Failed to resolve entry file '{trimmed}': {e}"))?;
    if !canon_entry.starts_with(&canon_dir) {
        return Err(format!(
            "Entry path '{trimmed}' escapes the plugin directory"
        ));
    }

    Ok(canon_entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_parse_valid_manifest_with_optional_wave2_tables() {
        let toml = r#"
id = "dev.eclipse.midnight-rose"
name = "Midnight Rose"
version = "1.0.0"
api_version = "1"
kind = "theme"
entry = "theme.toml"
author = "Eclipse Community"
description = "Warm dark rose accents"
capabilities = ["theme.palette", "theme.cli"]

[permissions]
filesystem = "none"

[settings]
intensity = 0.8
"#;
        let m = parse_manifest(toml).expect("valid manifest");
        assert_eq!(m.id, "dev.eclipse.midnight-rose");
        assert_eq!(m.name, "Midnight Rose");
        assert_eq!(m.kind, PluginKind::Theme);
        assert_eq!(m.author.as_deref(), Some("Eclipse Community"));
        assert_eq!(m.capabilities, vec!["theme.palette", "theme.cli"]);
        assert!(m.permissions.is_some());
        assert!(m.settings.is_some());
    }

    #[test]
    fn test_parse_manifest_rejects_bad_api_version_and_unknown_kind() {
        let bad_api = r#"
id = "bad.api"
name = "Bad API"
version = "0.1.0"
api_version = "2"
kind = "theme"
entry = "theme.toml"
"#;
        let err = parse_manifest(bad_api).unwrap_err();
        assert!(err.contains("Unsupported api_version '2'"));

        let future_kind = r#"
id = "future.midi"
name = "Future MIDI"
version = "0.1.0"
api_version = "1"
kind = "midi"
entry = "midi.wasm"
"#;
        let parsed = parse_manifest(future_kind).expect("unknown kind parses cleanly");
        assert_eq!(parsed.kind, PluginKind::Unknown("midi".to_string()));
        assert!(!parsed.kind.is_supported());
    }

    #[test]
    fn test_resolve_safe_entry_path_blocks_traversal_and_absolute() {
        let dir = TempDir::new().unwrap();
        let plugin_dir = dir.path().join("sample");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("theme.toml"), "accent = \"#FF5588\"\n").unwrap();
        fs::write(dir.path().join("evil.toml"), "accent = \"#FFFFFF\"\n").unwrap();

        let ok = resolve_safe_entry_path(&plugin_dir, "theme.toml").expect("valid entry");
        assert!(ok.ends_with("theme.toml"));

        let err_trav = resolve_safe_entry_path(&plugin_dir, "../../evil.toml").unwrap_err();
        assert!(err_trav.contains("escapes"));

        let err_parent = resolve_safe_entry_path(&plugin_dir, "../evil.toml").unwrap_err();
        assert!(err_parent.contains("escapes"));

        let err_missing = resolve_safe_entry_path(&plugin_dir, "missing.toml").unwrap_err();
        assert!(err_missing.contains("does not exist"));
    }

    #[test]
    fn test_parse_lua_manifest_with_permissions_and_setting_schemas() {
        let toml = r#"
id = "org.eclipse.lastfm"
name = "Last.fm Scrobbler"
version = "1.0.0"
api_version = "1"
kind = "lua"
entry = "main.lua"
capabilities = ["scrobble"]

[permissions]
http_hosts = ["ws.audioscrobbler.com"]

[settings.api_key]
label = "API Key"
type = "secret"
description = "Last.fm application key"

[settings.enabled_extra]
label = "Extra"
type = "bool"
default = true
"#;
        let m = parse_manifest(toml).expect("valid lua manifest");
        assert_eq!(m.kind, PluginKind::Lua);
        assert!(m.kind.is_supported());
        assert_eq!(m.parsed_permissions.http_hosts, vec!["ws.audioscrobbler.com"]);
        assert_eq!(m.setting_schemas.len(), 2);
        assert_eq!(m.setting_schemas[0].value_type, PluginSettingType::Secret);
        assert_eq!(m.setting_schemas[1].default.as_deref(), Some("true"));
        assert!(!m.parsed_permissions.discord_rpc);
    }

    #[test]
    fn test_parse_visualizer_manifest_and_discord_rpc_permission() {
        let vis_toml = r#"
id = "eclipse.example.aurora-visualizer"
name = "Aurora Ribbons"
version = "1.0.0"
api_version = "1"
kind = "visualizer"
entry = "shader.glsl"
"#;
        let vis = parse_manifest(vis_toml).expect("valid visualizer manifest");
        assert_eq!(vis.kind, PluginKind::Visualizer);
        assert_eq!(vis.kind.label(), "VISUALIZER");
        assert!(vis.kind.is_supported());

        let dir = TempDir::new().unwrap();
        let plugin_dir = dir.path().join("aurora");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(dir.path().join("evil.glsl"), "void main() {}").unwrap();
        let err = resolve_safe_entry_path(&plugin_dir, "../../evil.glsl").unwrap_err();
        assert!(err.contains("escapes"));

        let rpc_toml = r#"
id = "eclipse.example.discord-rpc"
name = "Discord RPC"
version = "1.0.0"
api_version = "1"
kind = "lua"
entry = "main.lua"
capabilities = ["presence"]

[permissions]
discord_rpc = true
"#;
        let rpc = parse_manifest(rpc_toml).expect("valid discord rpc manifest");
        assert!(rpc.parsed_permissions.discord_rpc);

        let bad_perm = r#"
id = "bad.perm"
name = "Bad"
version = "1.0.0"
api_version = "1"
kind = "lua"
entry = "main.lua"

[permissions]
discord_rpc = "yes"
"#;
        assert!(parse_manifest(bad_perm).is_err());
    }

    #[test]
    fn test_parse_dsp_manifest_trust_permissions_and_number_sliders() {
        let decl = parse_manifest(include_str!("../../examples/plugins/warm-vinyl-dsp/plugin.toml"))
            .expect("valid declarative dsp manifest");
        assert_eq!(decl.kind, PluginKind::Dsp);
        assert_eq!(decl.kind.label(), "DSP");
        assert!(decl.kind.is_supported());
        assert!(!decl.parsed_permissions.native_code);
        assert!(decl.setting_schemas.iter().all(|s| s.min.is_some() && s.max.is_some()));

        let native_missing_perm = r#"
id = "com.test.native"
name = "Native DSP"
version = "1.0.0"
api_version = "1"
kind = "dsp"
entry = "filter.dll"
"#;
        let err = parse_manifest(native_missing_perm).unwrap_err();
        assert!(err.contains("native_code = true"));

        let native_ok = r#"
id = "com.test.native"
name = "Native DSP"
version = "1.0.0"
api_version = "1"
kind = "dsp"
entry = "filter.so"

[permissions]
native_code = true
"#;
        let parsed = parse_manifest(native_ok).expect("native dsp with permission parses");
        assert!(parsed.parsed_permissions.native_code);

        let bad_ext = r#"
id = "com.test.bad-ext"
name = "Bad"
version = "1.0.0"
api_version = "1"
kind = "dsp"
entry = "main.lua"
"#;
        assert!(parse_manifest(bad_ext).is_err());
    }
}
