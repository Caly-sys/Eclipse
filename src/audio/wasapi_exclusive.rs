//! Windows WASAPI Exclusive Mode bit-perfect output stream.
//! Falls back cleanly to Shared mode whenever the endpoint is in use,
//! rejects exclusive formats, or resets mid-stream.

use crate::audio::visualizer::AudioTapBuffer;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use wasapi::{
    AudioClient, Device, DeviceEnumerator, Direction, SampleType, StreamMode, WasapiError,
    WaveFormat,
};

const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004_u32 as i32;
const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008_u32 as i32;
const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000A_u32 as i32;
const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: i32 = 0x8889_000E_u32 as i32;
const AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED: i32 = 0x8889_0019_u32 as i32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExclusiveFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub store_bits: u16,
    pub is_float: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExclusiveFallbackReason {
    DeviceInUse(String),
    UnsupportedFormat(String),
    DeviceNotFound(String),
    StreamReset(String),
    InitFailed(String),
}

impl fmt::Display for ExclusiveFallbackReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceInUse(dev) => write!(
                f,
                "Device '{dev}' is busy or blocks WASAPI Exclusive (virtual driver or another app) - try a hardware output like Realtek Audio."
            ),
            Self::UnsupportedFormat(dev) => write!(
                f,
                "Device '{dev}' does not support WASAPI Exclusive (virtual driver or unsupported format) - try a hardware output like Realtek Audio."
            ),
            Self::DeviceNotFound(name) => write!(
                f,
                "Output device '{name}' not found - using Shared default."
            ),
            Self::StreamReset(dev) => write!(
                f,
                "Audio output '{dev}' reset - switched to Shared mode."
            ),
            Self::InitFailed(msg) => write!(
                f,
                "WASAPI Exclusive unavailable ({msg}) - using Shared mode."
            ),
        }
    }
}

/// Ordered depth/type specs for exclusive bit-perfect negotiation:
/// 32-bit float, 24-bit in 32-bit int, 24-bit packed int, 16-bit int.
pub fn exclusive_candidate_specs() -> [(usize, usize, SampleType); 4] {
    [
        (32, 32, SampleType::Float),
        (32, 24, SampleType::Int),
        (24, 24, SampleType::Int),
        (16, 16, SampleType::Int),
    ]
}

/// Builds ordered `(sample_rate, store_bits, valid_bits, sample_type)` candidates:
/// tries native `track_sr` first across all bit depths, then falls back to `mix_sr`
/// when hardware endpoints only unlock Exclusive at their configured rate (e.g. 48 kHz).
pub fn build_exclusive_format_candidates(
    track_sr: u32,
    mix_sr: Option<u32>,
) -> Vec<(u32, usize, usize, SampleType)> {
    let primary_sr = track_sr.max(8000);
    let specs = exclusive_candidate_specs();
    let mut candidates = Vec::with_capacity(specs.len() * 2);
    for (store, valid, st) in specs {
        candidates.push((primary_sr, store, valid, st));
    }
    if let Some(msr) = mix_sr.filter(|&r| r >= 8000 && r != primary_sr) {
        for (store, valid, st) in specs {
            candidates.push((msr, store, valid, st));
        }
    }
    candidates
}

/// Computes the exact Windows WASAPI 100-nanosecond period duration for `buffer_frames` at `sample_rate`.
pub fn calculate_aligned_period_hns(buffer_frames: u32, sample_rate: u32) -> i64 {
    let frames = buffer_frames.max(1) as i128;
    let sr = sample_rate.max(1) as i128;
    (((10_000_000_i128 * frames) + (sr / 2)) / sr) as i64
}

fn find_render_device(device_name: Option<&str>) -> Result<(Device, String), ExclusiveFallbackReason> {
    let _ = wasapi::initialize_mta();
    let enumerator = DeviceEnumerator::new()
        .map_err(|e| ExclusiveFallbackReason::InitFailed(e.to_string()))?;

    if let Some(target) = device_name {
        let trimmed = target.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("System default") {
            let collection = enumerator
                .get_device_collection(Direction::Render)
                .map_err(|e| ExclusiveFallbackReason::InitFailed(e.to_string()))?;
            for dev in (&collection).into_iter().flatten() {
                if let Ok(name) = dev.get_friendlyname() {
                    if name == trimmed {
                        return Ok((dev, name));
                    }
                }
            }
            return Err(ExclusiveFallbackReason::DeviceNotFound(trimmed.to_string()));
        }
    }

    let dev = enumerator
        .get_default_device(Direction::Render)
        .map_err(|e| ExclusiveFallbackReason::InitFailed(e.to_string()))?;
    let name = dev
        .get_friendlyname()
        .unwrap_or_else(|_| "System default".to_string());
    Ok((dev, name))
}

fn map_wasapi_error(err: &WasapiError, device_name: &str) -> ExclusiveFallbackReason {
    match err {
        WasapiError::UnsupportedFormat => {
            ExclusiveFallbackReason::UnsupportedFormat(device_name.to_string())
        }
        WasapiError::DeviceNotFound(name) => ExclusiveFallbackReason::DeviceNotFound(name.clone()),
        WasapiError::Windows(win_err) => {
            let code = win_err.code().0;
            if code == AUDCLNT_E_DEVICE_IN_USE || code == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
                ExclusiveFallbackReason::DeviceInUse(device_name.to_string())
            } else if code == AUDCLNT_E_UNSUPPORTED_FORMAT {
                ExclusiveFallbackReason::UnsupportedFormat(device_name.to_string())
            } else if code == AUDCLNT_E_DEVICE_INVALIDATED {
                ExclusiveFallbackReason::StreamReset(device_name.to_string())
            } else {
                ExclusiveFallbackReason::InitFailed(format!("{device_name}: {}", win_err.message()))
            }
        }
        other => ExclusiveFallbackReason::InitFailed(format!("{device_name}: {other}")),
    }
}

fn negotiate_exclusive_format(
    client: &AudioClient,
    sample_rate: u32,
    channels: u16,
    device_name: &str,
) -> Result<(WaveFormat, ExclusiveFormat), ExclusiveFallbackReason> {
    let ch = channels.max(1) as usize;
    let mix_sr = client.get_mixformat().ok().map(|m| m.get_samplespersec());
    let candidates = build_exclusive_format_candidates(sample_rate, mix_sr);

    for (sr, store_bits, valid_bits, sample_type) in candidates {
        let candidate = WaveFormat::new(store_bits, valid_bits, sample_type, sr as usize, ch, None);
        if let Ok(accepted) = client.is_supported_exclusive_with_quirks(&candidate) {
            let fmt = ExclusiveFormat {
                sample_rate: accepted.get_samplespersec(),
                channels: accepted.get_nchannels(),
                bit_depth: accepted.get_validbitspersample(),
                store_bits: accepted.get_bitspersample(),
                is_float: matches!(sample_type, SampleType::Float),
            };
            return Ok((accepted, fmt));
        }
    }
    Err(ExclusiveFallbackReason::UnsupportedFormat(
        device_name.to_string(),
    ))
}

fn initialize_exclusive_client(
    dev: &Device,
    resolved_name: &str,
    accepted_fmt: &WaveFormat,
    buffer_ms: u32,
) -> Result<AudioClient, ExclusiveFallbackReason> {
    let mut client = dev
        .get_iaudioclient()
        .map_err(|e| map_wasapi_error(&e, resolved_name))?;

    let desired_hns = (buffer_ms.clamp(20, 200) as i64) * 10_000;
    let (default_period, min_period) = client
        .get_device_period()
        .map_err(|e| map_wasapi_error(&e, resolved_name))?;
    let period_hns = client
        .calculate_aligned_period_near(
            desired_hns.max(min_period).min(default_period.max(100_000)),
            Some(128),
            accepted_fmt,
        )
        .unwrap_or(default_period);

    match client.initialize_client(
        accepted_fmt,
        Direction::Render,
        StreamMode::EventsExclusive { period_hns },
        None,
    ) {
        Ok(()) => Ok(client),
        Err(WasapiError::Windows(werr)) if werr.code().0 == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
            // Microsoft WASAPI spec recovery: read GetBufferSize, compute exact aligned period,
            // release old IAudioClient, acquire a fresh IAudioClient, and re-initialize once.
            let aligned_frames = client
                .get_buffer_size()
                .map_err(|e| map_wasapi_error(&e, resolved_name))?;
            let aligned_hns =
                calculate_aligned_period_hns(aligned_frames, accepted_fmt.get_samplespersec());
            drop(client);
            let mut fresh_client = dev
                .get_iaudioclient()
                .map_err(|e| map_wasapi_error(&e, resolved_name))?;
            fresh_client
                .initialize_client(
                    accepted_fmt,
                    Direction::Render,
                    StreamMode::EventsExclusive {
                        period_hns: aligned_hns,
                    },
                    None,
                )
                .map_err(|e| map_wasapi_error(&e, resolved_name))?;
            Ok(fresh_client)
        }
        Err(err) => Err(map_wasapi_error(&err, resolved_name)),
    }
}

/// Probes whether `device_name` (or System Default when `None`) can open a WASAPI Exclusive session.
/// Acquires and immediately releases the probe `IAudioClient`.
pub fn probe_exclusive_support(
    device_name: Option<&str>,
    buffer_ms: u32,
) -> Result<(String, ExclusiveFormat), ExclusiveFallbackReason> {
    let (dev, resolved_name) = find_render_device(device_name)?;
    let probe_client = dev
        .get_iaudioclient()
        .map_err(|e| map_wasapi_error(&e, &resolved_name))?;
    let probe_sr = probe_client
        .get_mixformat()
        .map(|m| m.get_samplespersec())
        .unwrap_or(48_000);
    let (accepted_fmt, fmt_info) =
        negotiate_exclusive_format(&probe_client, probe_sr, 2, &resolved_name)?;
    drop(probe_client);
    let initialized = initialize_exclusive_client(&dev, &resolved_name, &accepted_fmt, buffer_ms)?;
    drop(initialized);
    Ok((resolved_name, fmt_info))
}

fn pack_samples_into_bytes(samples: &[f32], fmt: &ExclusiveFormat, out: &mut Vec<u8>) {
    out.clear();
    if fmt.is_float && fmt.store_bits == 32 {
        out.reserve(samples.len() * 4);
        for &s in samples {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            out.extend_from_slice(&clamped.to_le_bytes());
        }
    } else if !fmt.is_float && fmt.store_bits == 32 {
        // 24-bit signed valid inside 32-bit container (MSB aligned)
        out.reserve(samples.len() * 4);
        for &s in samples {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let i24 = (clamped * 8_388_607.0).round() as i32;
            let shifted = i24 << 8;
            out.extend_from_slice(&shifted.to_le_bytes());
        }
    } else if !fmt.is_float && fmt.store_bits == 24 {
        out.reserve(samples.len() * 3);
        for &s in samples {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let i24 = (clamped * 8_388_607.0).round() as i32;
            let bytes = i24.to_le_bytes();
            out.extend_from_slice(&bytes[0..3]);
        }
    } else {
        out.reserve(samples.len() * 2);
        for &s in samples {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let i16_val = (clamped * 32_767.0).round() as i16;
            out.extend_from_slice(&i16_val.to_le_bytes());
        }
    }
}

pub type ExclusiveSamplePullFn = Box<dyn FnMut(&mut [f32]) -> bool + Send>;

pub struct WasapiExclusiveOutput {
    device_name: String,
    format: ExclusiveFormat,
    stop_flag: Arc<AtomicBool>,
    disconnected: Arc<AtomicBool>,
    notice: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiExclusiveOutput {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        device_name: Option<&str>,
        sample_rate: u32,
        channels: u16,
        buffer_ms: u32,
        mut pull_samples: ExclusiveSamplePullFn,
        tap_buffer: Arc<Mutex<AudioTapBuffer>>,
        volume_bits: Arc<AtomicU32>,
        muted: Arc<AtomicBool>,
        paused: Arc<AtomicBool>,
    ) -> Result<Self, ExclusiveFallbackReason> {
        let requested_dev = device_name.map(|s| s.to_string());
        let (init_tx, init_rx) =
            mpsc::sync_channel::<Result<(String, ExclusiveFormat), ExclusiveFallbackReason>>(1);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let disconnected = Arc::new(AtomicBool::new(false));
        let notice: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let stop_clone = stop_flag.clone();
        let disc_clone = disconnected.clone();
        let notice_clone = notice.clone();

        let thread = thread::Builder::new()
            .name("eclipse-wasapi-exclusive".to_string())
            .spawn(move || {
                let _ = wasapi::initialize_mta();

                let setup = (|| -> Result<
                    (
                        AudioClient,
                        wasapi::AudioRenderClient,
                        wasapi::Handle,
                        u32,
                        String,
                        ExclusiveFormat,
                    ),
                    ExclusiveFallbackReason,
                > {
                    let (dev, resolved_name) = find_render_device(requested_dev.as_deref())?;
                    let probe_client = dev
                        .get_iaudioclient()
                        .map_err(|e| map_wasapi_error(&e, &resolved_name))?;
                    let (accepted_fmt, fmt_info) =
                        negotiate_exclusive_format(&probe_client, sample_rate, channels, &resolved_name)?;
                    drop(probe_client);

                    let client =
                        initialize_exclusive_client(&dev, &resolved_name, &accepted_fmt, buffer_ms)?;

                    let event = client
                        .set_get_eventhandle()
                        .map_err(|e| map_wasapi_error(&e, &resolved_name))?;
                    let buf_frames = client
                        .get_buffer_size()
                        .map_err(|e| map_wasapi_error(&e, &resolved_name))?;
                    let render_client = client
                        .get_audiorenderclient()
                        .map_err(|e| map_wasapi_error(&e, &resolved_name))?;

                    Ok((
                        client,
                        render_client,
                        event,
                        buf_frames,
                        resolved_name,
                        fmt_info,
                    ))
                })();

                let (client, render_client, event, buf_frames, resolved_name, fmt_info) =
                    match setup {
                        Ok(tuple) => {
                            let _ = init_tx.send(Ok((tuple.4.clone(), tuple.5.clone())));
                            tuple
                        }
                        Err(reason) => {
                            let _ = init_tx.send(Err(reason));
                            return;
                        }
                    };

                // Prime buffer with silence and start event-driven rendering
                let ch = fmt_info.channels.max(1) as usize;
                let bytes_per_sample = (fmt_info.store_bits / 8).max(2) as usize;
                let prime_bytes = vec![0u8; (buf_frames as usize) * ch * bytes_per_sample];
                let _ = render_client.write_to_device(&prime_bytes, None);

                if let Err(err) = client.start_stream() {
                    if !stop_clone.load(Ordering::Acquire) {
                        disc_clone.store(true, Ordering::Release);
                        if let Ok(mut n) = notice_clone.lock() {
                            *n = Some(map_wasapi_error(&err, &resolved_name).to_string());
                        }
                    }
                    return;
                }

                let mut f32_buf: Vec<f32> = Vec::with_capacity((buf_frames as usize) * ch);
                let mut byte_buf: Vec<u8> =
                    Vec::with_capacity((buf_frames as usize) * ch * bytes_per_sample);

                while !stop_clone.load(Ordering::Acquire) {
                    if let Err(err) = event.wait_for_event(200) {
                        if stop_clone.load(Ordering::Acquire) {
                            break;
                        }
                        if !matches!(err, WasapiError::EventTimeout) {
                            disc_clone.store(true, Ordering::Release);
                            if let Ok(mut n) = notice_clone.lock() {
                                *n = Some(
                                    ExclusiveFallbackReason::StreamReset(resolved_name.clone())
                                        .to_string(),
                                );
                            }
                            break;
                        }
                        continue;
                    }

                    if stop_clone.load(Ordering::Acquire) {
                        break;
                    }

                    let avail_frames = match client.get_available_space_in_frames() {
                        Ok(f) => f as usize,
                        Err(err) => {
                            if !stop_clone.load(Ordering::Acquire) {
                                let reason = map_wasapi_error(&err, &resolved_name);
                                disc_clone.store(true, Ordering::Release);
                                if let Ok(mut n) = notice_clone.lock() {
                                    *n = Some(reason.to_string());
                                }
                            }
                            break;
                        }
                    };

                    let frames = avail_frames.min(buf_frames as usize);
                    if frames == 0 {
                        continue;
                    }

                    let needed = frames * ch;
                    f32_buf.resize(needed, 0.0);

                    if paused.load(Ordering::Relaxed) {
                        f32_buf.fill(0.0);
                    } else {
                        let _active = pull_samples(&mut f32_buf);
                        if let Ok(mut tap) = tap_buffer.try_lock() {
                            tap.push_interleaved(&f32_buf, fmt_info.channels, fmt_info.sample_rate);
                        }
                        let gain = if muted.load(Ordering::Relaxed) {
                            0.0
                        } else {
                            f32::from_bits(volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
                        };
                        if (gain - 1.0).abs() > 1e-6 {
                            for s in &mut f32_buf {
                                *s *= gain;
                            }
                        }
                    }

                    pack_samples_into_bytes(&f32_buf, &fmt_info, &mut byte_buf);
                    if let Err(err) = render_client.write_to_device(&byte_buf, None) {
                        if !stop_clone.load(Ordering::Acquire) {
                            let reason = map_wasapi_error(&err, &resolved_name);
                            disc_clone.store(true, Ordering::Release);
                            if let Ok(mut n) = notice_clone.lock() {
                                *n = Some(reason.to_string());
                            }
                        }
                        break;
                    }
                }

                let _ = client.stop_stream();
            })
            .map_err(|e| ExclusiveFallbackReason::InitFailed(e.to_string()))?;

        match init_rx.recv() {
            Ok(Ok((resolved_name, format))) => Ok(Self {
                device_name: resolved_name,
                format,
                stop_flag,
                disconnected,
                notice,
                thread: Some(thread),
            }),
            Ok(Err(reason)) => {
                let _ = thread.join();
                Err(reason)
            }
            Err(_) => {
                let _ = thread.join();
                Err(ExclusiveFallbackReason::InitFailed(
                    "Exclusive thread exited before initialization".to_string(),
                ))
            }
        }
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn format(&self) -> &ExclusiveFormat {
        &self.format
    }

    pub fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    pub fn take_notice(&self) -> Option<String> {
        self.notice.lock().ok().and_then(|mut n| n.take())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WasapiExclusiveOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_candidate_format_priority_order_and_mix_fallback() {
        let specs = exclusive_candidate_specs();
        assert_eq!(specs[0], (32, 32, SampleType::Float));
        assert_eq!(specs[1], (32, 24, SampleType::Int));
        assert_eq!(specs[2], (24, 24, SampleType::Int));
        assert_eq!(specs[3], (16, 16, SampleType::Int));

        // 44.1 kHz track with 48 kHz mix rate expands cleanly to 8 candidates
        let expanded = build_exclusive_format_candidates(44_100, Some(48_000));
        assert_eq!(expanded.len(), 8);
        assert_eq!(expanded[0], (44_100, 32, 32, SampleType::Float));
        assert_eq!(expanded[3], (44_100, 16, 16, SampleType::Int));
        assert_eq!(expanded[4], (48_000, 32, 32, SampleType::Float));
        assert_eq!(expanded[7], (48_000, 16, 16, SampleType::Int));

        // Same mix rate as track rate deduplicates to 4 candidates
        let dedup = build_exclusive_format_candidates(48_000, Some(48_000));
        assert_eq!(dedup.len(), 4);
    }

    #[test]
    fn test_calculate_aligned_period_hns_exact_rounding() {
        assert_eq!(calculate_aligned_period_hns(480, 48_000), 100_000);
        assert_eq!(calculate_aligned_period_hns(441, 44_100), 100_000);
        assert_eq!(calculate_aligned_period_hns(512, 48_000), 106_667);
    }

    #[test]
    fn test_pack_samples_16bit_clamps_non_finite() {
        let fmt = ExclusiveFormat {
            sample_rate: 44_100,
            channels: 2,
            bit_depth: 16,
            store_bits: 16,
            is_float: false,
        };
        let mut out = Vec::new();
        pack_samples_into_bytes(&[1.5, -1.5, f32::NAN, 0.0], &fmt, &mut out);
        assert_eq!(out.len(), 8);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 32_767);
        assert_eq!(i16::from_le_bytes([out[2], out[3]]), -32_767);
        assert_eq!(i16::from_le_bytes([out[4], out[5]]), 0);
        assert_eq!(i16::from_le_bytes([out[6], out[7]]), 0);
    }

    #[test]
    fn test_fallback_reason_messages_never_mention_paused() {
        let in_use = ExclusiveFallbackReason::DeviceInUse("Speakers (FxSound)".into()).to_string();
        assert!(in_use.contains("Speakers (FxSound)"));
        assert!(!in_use.contains("paused"));

        let unsup = ExclusiveFallbackReason::UnsupportedFormat("FxSound Audio Enhancer".into())
            .to_string();
        assert!(unsup.contains("FxSound Audio Enhancer"));
        assert!(!unsup.contains("paused"));

        let reset = ExclusiveFallbackReason::StreamReset("Realtek Audio".into()).to_string();
        assert!(reset.contains("Shared mode"));
        assert!(!reset.contains("paused"));
    }
}
