pub mod discord_ipc;
pub mod dsp_cabi;
pub mod dsp_loader;
pub mod host_api;
pub mod manager;
pub mod manifest;
pub mod runtime;
pub mod theme_loader;
pub mod visualizer_loader;

pub use discord_ipc::{
    build_handshake_payload, build_set_activity_payload, encode_ipc_frame, DiscordActivity,
    DiscordIpcTransport, NativeDiscordIpc, IPC_OP_CLOSE, IPC_OP_FRAME, IPC_OP_HANDSHAKE,
};
pub use dsp_cabi::{
    compute_file_sha256, validate_descriptor, CAbiDspProcessor, EclipseDspV1Descriptor,
    ECLIPSE_DSP_ABI_VERSION, ECLIPSE_DSP_DESCRIPTOR_SYMBOL,
};
pub use dsp_loader::{
    load_declarative_dsp_from_path, parse_declarative_dsp, safety_soft_clamp, AtomicParamBank,
    DeclarativeDspProcessor, DeclarativeDspSpec, DspProcessor, DspSlotTelemetry, PluginDspBridge,
    SafeDspChain, SafeDspSlot, MAX_DSP_PARAMS,
};
pub use host_api::{
    md5_hex, validate_cover_download_url, validate_http_url, HttpRequest, HttpResponse,
    PluginHttpTransport, PluginLogBuffer, PluginLogEntry, PluginLyricsResult, PluginMetadataPatch,
    PluginPresenceState, PluginTrackInfo, UreqTransport,
};
pub use manager::{
    plugins_dir, InstalledPlugin, LuaPluginSnapshot, PluginLyricsHandle, PluginManager,
    PluginPollResult, PresenceAction, PresenceTracker, ScrobbleActions, ScrobbleTracker,
};
pub use manifest::{
    PluginKind, PluginManifest, PluginPermissions, PluginSettingSchema, PluginSettingType,
    PluginStatus, SUPPORTED_API_VERSION,
};
pub use visualizer_loader::{
    compute_visualizer_uniforms, load_visualizer_shader_from_path, paint_custom_visualizer,
    GlVisualizerRenderer, VisualizerUniforms,
};
