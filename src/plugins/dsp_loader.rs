use serde::Deserialize;
use std::collections::HashMap;
use std::f32::consts::PI;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};

pub const MAX_DSP_PARAMS: usize = 32;
pub const MAX_DSP_CHANNELS: usize = 8;
const MAX_CONSECUTIVE_FAULT_BLOCKS: u32 = 3;
const FAULTY_SAMPLES_IMMEDIATE_BYPASS: usize = 16;

/// Wait-free atomic parameter bank shared between Settings sliders and the real-time audio thread.
#[derive(Debug)]
pub struct AtomicParamBank {
    values: [AtomicU32; MAX_DSP_PARAMS],
}

impl Default for AtomicParamBank {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomicParamBank {
    pub fn new() -> Self {
        Self {
            values: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
        }
    }

    #[inline]
    pub fn set(&self, index: usize, value: f32) {
        if index < MAX_DSP_PARAMS && value.is_finite() {
            self.values[index].store(value.to_bits(), Ordering::Release);
        }
    }

    #[inline]
    pub fn get(&self, index: usize) -> f32 {
        if index < MAX_DSP_PARAMS {
            let v = f32::from_bits(self.values[index].load(Ordering::Acquire));
            if v.is_finite() {
                v
            } else {
                0.0
            }
        } else {
            0.0
        }
    }
}

/// Real-time audio DSP processor interface.
/// Implementations must avoid heap allocation, locks, and I/O inside `reset` and `process_interleaved`.
pub trait DspProcessor: Send {
    fn reset(&mut self, sample_rate: u32, channels: u16);
    fn process_interleaved(&mut self, samples: &mut [f32], frames: usize, channels: u16);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiquadKind {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

impl BiquadKind {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "peaking" => Ok(Self::Peaking),
            "lowshelf" | "low_shelf" => Ok(Self::LowShelf),
            "highshelf" | "high_shelf" => Ok(Self::HighShelf),
            "lowpass" | "low_pass" => Ok(Self::LowPass),
            "highpass" | "high_pass" => Ok(Self::HighPass),
            other => Err(format!("Unsupported biquad type '{other}'")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DspStageSpec {
    Biquad {
        kind: BiquadKind,
        freq: f32,
        q: f32,
        gain_db: f32,
        param: Option<String>,
    },
    StereoWidth {
        width: f32,
        param: Option<String>,
    },
    Saturator {
        drive: f32,
        mix: f32,
        param: Option<String>,
    },
    Gain {
        gain_db: f32,
        param: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeclarativeDspSpec {
    pub stages: Vec<DspStageSpec>,
}

#[derive(Debug, Deserialize)]
struct RawDspFile {
    #[serde(default)]
    stage: Vec<RawDspStage>,
}

#[derive(Debug, Deserialize)]
struct RawDspStage {
    stage: String,
    #[serde(rename = "type")]
    filter_type: Option<String>,
    freq: Option<f32>,
    q: Option<f32>,
    gain_db: Option<f32>,
    width: Option<f32>,
    drive: Option<f32>,
    mix: Option<f32>,
    param: Option<String>,
}

fn clean_param_name(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Parses a declarative `dsp.toml` filter/FX chain without touching the filesystem.
pub fn parse_declarative_dsp(toml_str: &str) -> Result<DeclarativeDspSpec, String> {
    let raw: RawDspFile =
        toml::from_str(toml_str).map_err(|e| format!("Invalid dsp.toml: {e}"))?;
    if raw.stage.is_empty() {
        return Err("dsp.toml must define at least one [[stage]] entry".to_string());
    }

    let mut stages = Vec::with_capacity(raw.stage.len());
    for (idx, item) in raw.stage.into_iter().enumerate() {
        let param = clean_param_name(item.param);
        let parsed = match item.stage.trim().to_ascii_lowercase().as_str() {
            "biquad" => {
                let raw_ty = item
                    .filter_type
                    .as_deref()
                    .ok_or_else(|| format!("Stage #{idx} biquad requires 'type'"))?;
                let kind = BiquadKind::parse(raw_ty)?;
                let freq = item.freq.unwrap_or(1000.0);
                if !freq.is_finite() || freq <= 0.0 {
                    return Err(format!("Stage #{idx} biquad 'freq' must be finite and > 0"));
                }
                let q = item.q.unwrap_or(0.707);
                if !q.is_finite() || q <= 0.0 {
                    return Err(format!("Stage #{idx} biquad 'q' must be finite and > 0"));
                }
                let gain_db = item.gain_db.unwrap_or(0.0);
                if !gain_db.is_finite() {
                    return Err(format!("Stage #{idx} biquad 'gain_db' must be finite"));
                }
                DspStageSpec::Biquad {
                    kind,
                    freq: freq.clamp(20.0, 22_000.0),
                    q: q.clamp(0.1, 20.0),
                    gain_db: gain_db.clamp(-24.0, 24.0),
                    param,
                }
            }
            "stereo_width" => {
                let width = item.width.unwrap_or(1.0);
                if !width.is_finite() {
                    return Err(format!("Stage #{idx} stereo_width 'width' must be finite"));
                }
                DspStageSpec::StereoWidth {
                    width: width.clamp(0.0, 2.0),
                    param,
                }
            }
            "saturator" => {
                let drive = item.drive.unwrap_or(1.0);
                let mix = item.mix.unwrap_or(1.0);
                if !drive.is_finite() || !mix.is_finite() {
                    return Err(format!(
                        "Stage #{idx} saturator 'drive'/'mix' must be finite"
                    ));
                }
                DspStageSpec::Saturator {
                    drive: drive.clamp(0.0, 10.0),
                    mix: mix.clamp(0.0, 1.0),
                    param,
                }
            }
            "gain" => {
                let gain_db = item.gain_db.unwrap_or(0.0);
                if !gain_db.is_finite() {
                    return Err(format!("Stage #{idx} gain 'gain_db' must be finite"));
                }
                DspStageSpec::Gain {
                    gain_db: gain_db.clamp(-36.0, 24.0),
                    param,
                }
            }
            other => {
                return Err(format!("Unsupported DSP stage type '{other}'"));
            }
        };
        stages.push(parsed);
    }

    Ok(DeclarativeDspSpec { stages })
}

pub fn load_declarative_dsp_from_path(path: &Path) -> Result<DeclarativeDspSpec, String> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    parse_declarative_dsp(&content)
}

#[derive(Clone)]
struct BiquadRuntime {
    kind: BiquadKind,
    freq: f32,
    q: f32,
    gain_db: f32,
    param_idx: Option<usize>,
    smooth_val: f32,
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; MAX_DSP_CHANNELS],
    z2: [f32; MAX_DSP_CHANNELS],
}

impl BiquadRuntime {
    fn new(
        kind: BiquadKind,
        freq: f32,
        q: f32,
        gain_db: f32,
        param_idx: Option<usize>,
        sr: u32,
    ) -> Self {
        let initial = match kind {
            BiquadKind::LowPass | BiquadKind::HighPass => freq,
            BiquadKind::Peaking | BiquadKind::LowShelf | BiquadKind::HighShelf => gain_db,
        };
        let mut rt = Self {
            kind,
            freq,
            q,
            gain_db,
            param_idx,
            smooth_val: initial,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0; MAX_DSP_CHANNELS],
            z2: [0.0; MAX_DSP_CHANNELS],
        };
        rt.update_coeffs(sr);
        rt
    }

    fn update_coeffs(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000) as f32;
        let (eff_freq, eff_gain_db) = match self.kind {
            BiquadKind::LowPass | BiquadKind::HighPass => (self.smooth_val.clamp(20.0, 0.45 * sr), self.gain_db),
            BiquadKind::Peaking | BiquadKind::LowShelf | BiquadKind::HighShelf => {
                (self.freq.clamp(20.0, 0.45 * sr), self.smooth_val.clamp(-24.0, 24.0))
            }
        };

        let w0 = 2.0 * PI * eff_freq / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let q = self.q.clamp(0.1, 20.0);
        let alpha = sin_w0 / (2.0 * q);

        let (b0, b1, b2, a0, a1, a2) = match self.kind {
            BiquadKind::LowPass => (
                (1.0 - cos_w0) * 0.5,
                1.0 - cos_w0,
                (1.0 - cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            BiquadKind::HighPass => (
                (1.0 + cos_w0) * 0.5,
                -(1.0 + cos_w0),
                (1.0 + cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            BiquadKind::Peaking => {
                let a = 10.0f32.powf(eff_gain_db / 40.0);
                (
                    1.0 + alpha * a,
                    -2.0 * cos_w0,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos_w0,
                    1.0 - alpha / a,
                )
            }
            BiquadKind::LowShelf => {
                let a = 10.0f32.powf(eff_gain_db / 40.0);
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            BiquadKind::HighShelf => {
                let a = 10.0f32.powf(eff_gain_db / 40.0);
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
        };

        let inv_a0 = if a0.abs() > 1e-12 { 1.0 / a0 } else { 1.0 };
        self.b0 = b0 * inv_a0;
        self.b1 = b1 * inv_a0;
        self.b2 = b2 * inv_a0;
        self.a1 = a1 * inv_a0;
        self.a2 = a2 * inv_a0;
    }

    #[inline]
    fn reset(&mut self, sample_rate: u32) {
        self.z1 = [0.0; MAX_DSP_CHANNELS];
        self.z2 = [0.0; MAX_DSP_CHANNELS];
        self.update_coeffs(sample_rate);
    }

    fn process(&mut self, samples: &mut [f32], frames: usize, channels: usize, sr: u32, bank: &AtomicParamBank, block_alpha: f32) {
        if let Some(idx) = self.param_idx {
            let raw = bank.get(idx);
            let target = match self.kind {
                BiquadKind::LowPass | BiquadKind::HighPass => raw.clamp(20.0, 22_000.0),
                BiquadKind::Peaking | BiquadKind::LowShelf | BiquadKind::HighShelf => raw.clamp(-24.0, 24.0),
            };
            if (target - self.smooth_val).abs() > 1e-4 {
                self.smooth_val += (target - self.smooth_val) * block_alpha;
                self.update_coeffs(sr);
            }
        }

        let active_ch = channels.min(MAX_DSP_CHANNELS);
        for f in 0..frames {
            let base = f * channels;
            for ch in 0..active_ch {
                let x = samples[base + ch];
                let y = self.b0 * x + self.z1[ch];
                self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
                self.z2[ch] = self.b2 * x - self.a2 * y;
                samples[base + ch] = y;
            }
        }
    }
}

enum CompiledStage {
    Biquad(BiquadRuntime),
    StereoWidth {
        smooth_width: f32,
        param_idx: Option<usize>,
    },
    Saturator {
        smooth_drive: f32,
        mix: f32,
        param_idx: Option<usize>,
    },
    Gain {
        smooth_gain_db: f32,
        param_idx: Option<usize>,
    },
}

/// Pure-Rust, zero-unsafe, allocation-free declarative DSP processor built from `dsp.toml`.
pub struct DeclarativeDspProcessor {
    stages: Vec<CompiledStage>,
    params: Arc<AtomicParamBank>,
    sample_rate: u32,
}

impl DeclarativeDspProcessor {
    pub fn from_spec(
        spec: &DeclarativeDspSpec,
        param_indices: &HashMap<String, usize>,
        params: Arc<AtomicParamBank>,
        sample_rate: u32,
    ) -> Self {
        let sr = sample_rate.max(8_000);
        let mut stages = Vec::with_capacity(spec.stages.len());
        for st in &spec.stages {
            let compiled = match st {
                DspStageSpec::Biquad {
                    kind,
                    freq,
                    q,
                    gain_db,
                    param,
                } => {
                    let pidx = param.as_deref().and_then(|k| param_indices.get(k).copied());
                    CompiledStage::Biquad(BiquadRuntime::new(*kind, *freq, *q, *gain_db, pidx, sr))
                }
                DspStageSpec::StereoWidth { width, param } => {
                    let pidx = param.as_deref().and_then(|k| param_indices.get(k).copied());
                    CompiledStage::StereoWidth {
                        smooth_width: *width,
                        param_idx: pidx,
                    }
                }
                DspStageSpec::Saturator { drive, mix, param } => {
                    let pidx = param.as_deref().and_then(|k| param_indices.get(k).copied());
                    CompiledStage::Saturator {
                        smooth_drive: *drive,
                        mix: *mix,
                        param_idx: pidx,
                    }
                }
                DspStageSpec::Gain { gain_db, param } => {
                    let pidx = param.as_deref().and_then(|k| param_indices.get(k).copied());
                    CompiledStage::Gain {
                        smooth_gain_db: *gain_db,
                        param_idx: pidx,
                    }
                }
            };
            stages.push(compiled);
        }
        Self {
            stages,
            params,
            sample_rate: sr,
        }
    }
}

impl DspProcessor for DeclarativeDspProcessor {
    fn reset(&mut self, sample_rate: u32, _channels: u16) {
        self.sample_rate = sample_rate.max(8_000);
        for st in &mut self.stages {
            if let CompiledStage::Biquad(bq) = st {
                bq.reset(self.sample_rate);
            }
        }
    }

    fn process_interleaved(&mut self, samples: &mut [f32], frames: usize, channels: u16) {
        let ch = channels as usize;
        if ch == 0 || frames == 0 || samples.len() < frames * ch {
            return;
        }
        let sr = self.sample_rate.max(8_000) as f32;
        let sample_alpha = (1.0 - (-1.0 / (0.010 * sr)).exp()).clamp(0.0005, 1.0);
        let block_alpha = (1.0 - (-(frames as f32) / (0.010 * sr)).exp()).clamp(0.01, 1.0);

        for st in &mut self.stages {
            match st {
                CompiledStage::Biquad(bq) => {
                    bq.process(samples, frames, ch, self.sample_rate, &self.params, block_alpha);
                }
                CompiledStage::StereoWidth {
                    smooth_width,
                    param_idx,
                } => {
                    if ch < 2 {
                        continue;
                    }
                    let target = param_idx
                        .map(|idx| self.params.get(idx).clamp(0.0, 2.0))
                        .unwrap_or(*smooth_width);
                    for f in 0..frames {
                        *smooth_width += (target - *smooth_width) * sample_alpha;
                        let base = f * ch;
                        let l = samples[base];
                        let r = samples[base + 1];
                        let mid = 0.5 * (l + r);
                        let side = 0.5 * (l - r) * *smooth_width;
                        samples[base] = mid + side;
                        samples[base + 1] = mid - side;
                    }
                }
                CompiledStage::Saturator {
                    smooth_drive,
                    mix,
                    param_idx,
                } => {
                    let target = param_idx
                        .map(|idx| self.params.get(idx).clamp(0.0, 10.0))
                        .unwrap_or(*smooth_drive);
                    let mix_amt = *mix;
                    let total = frames * ch;
                    for f in 0..frames {
                        *smooth_drive += (target - *smooth_drive) * sample_alpha;
                        let k = 1.0 + *smooth_drive;
                        let norm = k.tanh().max(1e-4);
                        let base = f * ch;
                        for s in &mut samples[base..(base + ch).min(total)] {
                            let dry = *s;
                            let wet = (dry * k).tanh() / norm;
                            *s = dry + (wet - dry) * mix_amt;
                        }
                    }
                }
                CompiledStage::Gain {
                    smooth_gain_db,
                    param_idx,
                } => {
                    let target = param_idx
                        .map(|idx| self.params.get(idx).clamp(-36.0, 24.0))
                        .unwrap_or(*smooth_gain_db);
                    let total = frames * ch;
                    for f in 0..frames {
                        *smooth_gain_db += (target - *smooth_gain_db) * sample_alpha;
                        let lin = 10.0f32.powf(*smooth_gain_db / 20.0);
                        let base = f * ch;
                        for s in &mut samples[base..(base + ch).min(total)] {
                            *s *= lin;
                        }
                    }
                }
            }
        }
    }
}

/// Shared lock-free telemetry reported back to `PluginManager` off the audio thread.
#[derive(Debug)]
pub struct DspSlotTelemetry {
    pub plugin_id: String,
    pub bypassed: AtomicBool,
    pub fault_count: AtomicU32,
    pub fault_reported: AtomicBool,
}

impl DspSlotTelemetry {
    pub fn new(plugin_id: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            plugin_id: plugin_id.into(),
            bypassed: AtomicBool::new(false),
            fault_count: AtomicU32::new(0),
            fault_reported: AtomicBool::new(false),
        })
    }
}

/// Single plugin slot wrapped in ear-safety & NaN fault isolation.
pub struct SafeDspSlot {
    processor: Box<dyn DspProcessor>,
    telemetry: Arc<DspSlotTelemetry>,
    consecutive_fault_blocks: u32,
    last_sr: u32,
    last_ch: u16,
}

impl SafeDspSlot {
    pub fn new(
        plugin_id: impl Into<String>,
        processor: Box<dyn DspProcessor>,
        sample_rate: u32,
        channels: u16,
    ) -> (Self, Arc<DspSlotTelemetry>) {
        let telemetry = DspSlotTelemetry::new(plugin_id);
        let slot = Self {
            processor,
            telemetry: Arc::clone(&telemetry),
            consecutive_fault_blocks: 0,
            last_sr: sample_rate,
            last_ch: channels,
        };
        (slot, telemetry)
    }
}

/// Soft knee above `|1.0|` keeping peak levels bounded inside `[-2.0, 2.0]` and sanitizing NaN/Inf.
#[inline]
pub fn safety_soft_clamp(sample: f32) -> f32 {
    if !sample.is_finite() {
        return 0.0;
    }
    let abs = sample.abs();
    if abs <= 1.0 {
        sample
    } else {
        sample.signum() * (1.0 + (abs - 1.0).tanh())
    }
}

/// Ordered DSP plugin chain with per-slot NaN sanitization, consecutive-fault auto-bypass, and ceiling clamp.
#[derive(Default)]
pub struct SafeDspChain {
    slots: Vec<SafeDspSlot>,
}

impl SafeDspChain {
    pub fn from_slots(slots: Vec<SafeDspSlot>) -> Self {
        Self { slots }
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn process_interleaved(
        &mut self,
        samples: &mut [f32],
        frames: usize,
        channels: u16,
        sample_rate: u32,
    ) {
        let ch = channels as usize;
        let total = frames.saturating_mul(ch);
        if ch == 0 || total == 0 || samples.len() < total {
            return;
        }
        let slice = &mut samples[..total];
        let sr = sample_rate.max(8_000);

        for slot in &mut self.slots {
            if slot.telemetry.bypassed.load(Ordering::Acquire) {
                continue;
            }
            if slot.last_sr != sr || slot.last_ch != channels {
                slot.processor.reset(sr, channels);
                slot.last_sr = sr;
                slot.last_ch = channels;
            }

            slot.processor.process_interleaved(slice, frames, channels);

            let mut non_finite = 0usize;
            for s in slice.iter_mut() {
                if !s.is_finite() {
                    *s = 0.0;
                    non_finite += 1;
                } else {
                    *s = safety_soft_clamp(*s);
                }
            }

            if non_finite > 0 {
                slot.consecutive_fault_blocks = slot.consecutive_fault_blocks.saturating_add(1);
                slot.telemetry.fault_count.fetch_add(1, Ordering::Relaxed);
                if non_finite >= FAULTY_SAMPLES_IMMEDIATE_BYPASS
                    || slot.consecutive_fault_blocks >= MAX_CONSECUTIVE_FAULT_BLOCKS
                {
                    slot.telemetry.bypassed.store(true, Ordering::Release);
                }
            } else {
                slot.consecutive_fault_blocks = 0;
            }
        }
    }
}

/// Lock-free / wait-free bridge from `PluginManager` (UI thread) into Eclipse's audio threads.
pub struct PluginDspBridge {
    bypass_all: AtomicBool,
    has_active: AtomicBool,
    has_pending: AtomicBool,
    active: Mutex<SafeDspChain>,
    incoming: Mutex<Option<SafeDspChain>>,
    retired_tx: mpsc::SyncSender<SafeDspChain>,
    retired_rx: Mutex<mpsc::Receiver<SafeDspChain>>,
    telemetries: Mutex<Vec<Arc<DspSlotTelemetry>>>,
}

impl Default for PluginDspBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginDspBridge {
    pub fn new() -> Self {
        let (retired_tx, retired_rx) = mpsc::sync_channel(16);
        Self {
            bypass_all: AtomicBool::new(false),
            has_active: AtomicBool::new(false),
            has_pending: AtomicBool::new(false),
            active: Mutex::new(SafeDspChain::default()),
            incoming: Mutex::new(None),
            retired_tx,
            retired_rx: Mutex::new(retired_rx),
            telemetries: Mutex::new(Vec::new()),
        }
    }

    pub fn set_bypass_all(&self, bypass: bool) {
        self.bypass_all.store(bypass, Ordering::Release);
    }

    pub fn is_bypass_all(&self) -> bool {
        self.bypass_all.load(Ordering::Acquire)
    }

    /// UI-thread swap: installs a new chain + telemetry snapshot and frees any unconsumed old chain off audio thread.
    pub fn swap_chain(&self, chain: SafeDspChain, telemetries: Vec<Arc<DspSlotTelemetry>>) {
        let empty = chain.is_empty();
        if let Ok(mut t_guard) = self.telemetries.lock() {
            *t_guard = telemetries;
        }
        if let Ok(mut in_guard) = self.incoming.lock() {
            let old_unconsumed = in_guard.replace(chain);
            drop(in_guard);
            drop(old_unconsumed);
            self.has_active.store(!empty, Ordering::Release);
            self.has_pending.store(true, Ordering::Release);
        }
        self.drain_retired();
    }

    /// Frees any retired DSP chains off the audio thread.
    pub fn drain_retired(&self) {
        if let Ok(rx) = self.retired_rx.lock() {
            while let Ok(old) = rx.try_recv() {
                drop(old);
            }
        }
    }

    /// Returns plugin IDs that tripped NaN/Inf auto-bypass on the audio thread.
    pub fn take_faulted_plugin_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(guard) = self.telemetries.lock() {
            for t in guard.iter() {
                if t.bypassed.load(Ordering::Acquire) && !t.fault_reported.swap(true, Ordering::AcqRel)
                {
                    out.push(t.plugin_id.clone());
                }
            }
        }
        out
    }

    #[inline]
    pub fn should_process(&self) -> bool {
        !self.bypass_all.load(Ordering::Acquire)
            && (self.has_active.load(Ordering::Acquire)
                || self.has_pending.load(Ordering::Acquire))
    }

    /// Strict real-time audio callback entry: ZERO heap allocations, ZERO blocking locks, ZERO drops.
    pub fn process_interleaved_rt(
        &self,
        samples: &mut [f32],
        frames: usize,
        channels: u16,
        sample_rate: u32,
    ) {
        if self.bypass_all.load(Ordering::Acquire) {
            return;
        }

        if self.has_pending.load(Ordering::Acquire) {
            if let Ok(mut in_guard) = self.incoming.try_lock() {
                if let Some(new_chain) = in_guard.take() {
                    self.has_pending.store(false, Ordering::Release);
                    if let Ok(mut act_guard) = self.active.try_lock() {
                        let empty = new_chain.is_empty();
                        let old_chain = std::mem::replace(&mut *act_guard, new_chain);
                        self.has_active.store(!empty, Ordering::Release);
                        // Retire old chain onto UI thread so Drop never frees on the audio thread
                        let _ = self.retired_tx.try_send(old_chain);
                    } else {
                        // Put back gracefully for next audio block
                        *in_guard = Some(new_chain);
                        self.has_pending.store(true, Ordering::Release);
                    }
                } else {
                    self.has_pending.store(false, Ordering::Release);
                }
            }
        }

        if !self.has_active.load(Ordering::Acquire) {
            return;
        }

        if let Ok(mut act_guard) = self.active.try_lock() {
            act_guard.process_interleaved(samples, frames, channels, sample_rate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NaNBurstDsp {
        emit_nan: bool,
        gain: f32,
    }

    impl DspProcessor for NaNBurstDsp {
        fn reset(&mut self, _sample_rate: u32, _channels: u16) {}
        fn process_interleaved(&mut self, samples: &mut [f32], _frames: usize, _channels: u16) {
            for s in samples.iter_mut() {
                if self.emit_nan {
                    *s = f32::NAN;
                } else {
                    *s *= self.gain;
                }
            }
        }
    }

    #[test]
    fn test_warm_vinyl_declarative_dsp_processing_and_live_params() {
        let toml = include_str!("../../examples/plugins/warm-vinyl-dsp/dsp.toml");
        let spec = parse_declarative_dsp(toml).expect("parse warm-vinyl-dsp/dsp.toml");

        let mut indices = HashMap::new();
        indices.insert("warmth_db".to_string(), 0);
        indices.insert("drive".to_string(), 1);
        indices.insert("width".to_string(), 2);

        let bank = Arc::new(AtomicParamBank::new());
        bank.set(0, 3.0);
        bank.set(1, 0.5);
        bank.set(2, 1.0);

        let mut proc = DeclarativeDspProcessor::from_spec(&spec, &indices, Arc::clone(&bank), 48_000);

        let mut buf = vec![0.0f32; 512 * 2];
        for (i, pair) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = i as f32 / 48_000.0;
            pair[0] = (2.0 * PI * 120.0 * t).sin() * 0.4;
            pair[1] = (2.0 * PI * 120.0 * t).sin() * 0.2;
        }
        let orig = buf.clone();
        proc.process_interleaved(&mut buf, 512, 2);
        assert!(buf.iter().all(|s| s.is_finite() && s.abs() <= 2.0));
        assert!(buf != orig);

        // Switching width to mono (0.0) collapses L/R difference cleanly after ramping
        bank.set(2, 0.0);
        for _ in 0..8 {
            let mut mono_buf = [0.5f32, -0.5f32].repeat(512);
            proc.process_interleaved(&mut mono_buf, 512, 2);
            let tail_diff = (mono_buf[1022] - mono_buf[1023]).abs();
            if tail_diff < 0.05 {
                assert!(tail_diff < 0.05);
                return;
            }
        }
        panic!("Stereo width parameter ramp did not converge toward mono");
    }

    #[test]
    fn test_safe_dsp_chain_sanitizes_nan_clamps_gain_and_auto_bypasses() {
        let bridge = PluginDspBridge::new();

        // 1. Extreme gain (+100x) is safely soft-clamped within [-2.0, 2.0]
        let (gain_slot, _) = SafeDspSlot::new(
            "gain.test",
            Box::new(NaNBurstDsp {
                emit_nan: false,
                gain: 100.0,
            }),
            48_000,
            2,
        );
        // 2. NaN emitter auto-bypasses after consecutive faults
        let (nan_slot, nan_tel) = SafeDspSlot::new(
            "nan.test",
            Box::new(NaNBurstDsp {
                emit_nan: true,
                gain: 1.0,
            }),
            48_000,
            2,
        );
        bridge.swap_chain(SafeDspChain::from_slots(vec![gain_slot, nan_slot]), vec![nan_tel]);

        let mut samples = [0.5f32; 64]; // 32 stereo frames -> 64 samples > immediate threshold
        bridge.process_interleaved_rt(&mut samples, 32, 2, 48_000);
        assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 2.0));
        assert_eq!(bridge.take_faulted_plugin_ids(), vec!["nan.test"]);

        // Test soft clamp directly preserves <= 1.0 bit-for-bit and bounds extreme inputs
        assert_eq!(safety_soft_clamp(0.75), 0.75);
        assert!((1.0..=2.0).contains(&safety_soft_clamp(50.0)));
        assert!((-2.0..=-1.0).contains(&safety_soft_clamp(-50.0)));
        assert_eq!(safety_soft_clamp(f32::INFINITY), 0.0);
    }
}
