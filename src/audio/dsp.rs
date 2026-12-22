//! Continuous sample-accurate audio mixer and DSP pipeline for Eclipse.
//! - Continuous output stream across Deck A (active) and Deck B (pre-buffered next track)
//! - Zero-silence gapless sample splice at exact track boundary
//! - Equal-power cosine/sine crossfade with short-track & same-album protection
//! - Anti-click micro-fades on manual track skips & trim/loop jumps
//!
//! Signal chain order:
//! `DeckTrack (decode / ReplayGain / linear resample) -> SpeedPitchProcessor ->`
//! `MixerInner (crossfade) -> PluginDspBridge (Wave 4 lock-free DSP + safety clamp) ->`
//! `TapSource / WASAPI Output`

use crate::plugins::PluginDspBridge;
use rodio::Source;
use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const SPEED_MIN: f32 = 0.50;
pub const SPEED_MAX: f32 = 2.00;
pub const SPEED_STEP: f32 = 0.05;

pub type BoxedSampleSource = Box<dyn Source<Item = f32> + Send>;

#[inline]
fn sanitize_stereo(frame: [f32; 2]) -> [f32; 2] {
    [
        if frame[0].is_finite() { frame[0].clamp(-1.0, 1.0) } else { 0.0 },
        if frame[1].is_finite() { frame[1].clamp(-1.0, 1.0) } else { 0.0 },
    ]
}

#[inline]
fn hermite_4pt(ym1: f32, y0: f32, y1: f32, y2: f32, t: f32) -> f32 {
    let c0 = y0;
    let c1 = 0.5 * (y1 - ym1);
    let c2 = ym1 - 2.5 * y0 + 2.0 * y1 - 0.5 * y2;
    let c3 = 0.5 * (y2 - ym1) + 1.5 * (y0 - y1);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// Pure-Rust live playback rate processor supporting:
/// - Exact bit-identical passthrough at `1.0x`
/// - Pitch-unlocked 4-point cubic Hermite varispeed (`pitch_lock == false`)
/// - Pitch-locked stereo WSOLA with 50% Hann OLA & cross-correlation (`pitch_lock == true`)
pub struct SpeedPitchProcessor {
    sample_rate: u32,
    speed: f32,
    pitch_lock: bool,
    input_buf: VecDeque<[f32; 2]>,
    output_buf: VecDeque<[f32; 2]>,
    varispeed_pos: f64,
    wsola_n: usize,
    wsola_hs: usize,
    wsola_search: usize,
    hann: Vec<f32>,
    ola_tail: Vec<[f32; 2]>,
    nat_cont: Vec<[f32; 2]>,
    first_grain: bool,
    src_eof: bool,
    pub clock_source_frames: f64,
}

impl SpeedPitchProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000);
        let wsola_n = if sr >= 88_200 { 2048 } else { 1024 };
        let wsola_hs = wsola_n / 2;
        let wsola_search = 128.min(wsola_hs / 4);
        let hann = (0..wsola_n)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * (i as f32) / (wsola_n as f32);
                0.5 * (1.0 - phase.cos())
            })
            .collect();

        Self {
            sample_rate: sr,
            speed: 1.0,
            pitch_lock: true,
            input_buf: VecDeque::with_capacity(wsola_n * 4),
            output_buf: VecDeque::with_capacity(wsola_hs * 2),
            varispeed_pos: 1.0,
            wsola_n,
            wsola_hs,
            wsola_search,
            hann,
            ola_tail: vec![[0.0, 0.0]; wsola_hs],
            nat_cont: vec![[0.0, 0.0]; wsola_hs],
            first_grain: true,
            src_eof: false,
            clock_source_frames: 0.0,
        }
    }

    pub fn is_bypass(&self) -> bool {
        (self.speed - 1.0).abs() < 1e-4 && self.output_buf.is_empty() && self.input_buf.is_empty()
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn pitch_lock(&self) -> bool {
        self.pitch_lock
    }

    pub fn set_target_sample_rate(&mut self, sr: u32) {
        let clamped = sr.max(8000);
        if clamped != self.sample_rate {
            let speed = self.speed;
            let lock = self.pitch_lock;
            let clock = self.clock_source_frames;
            *self = Self::new(clamped);
            self.speed = speed;
            self.pitch_lock = lock;
            self.clock_source_frames = clock;
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        let clamped = speed.clamp(SPEED_MIN, SPEED_MAX);
        if (self.speed - clamped).abs() > 1e-4 {
            let was_bypass = (self.speed - 1.0).abs() < 1e-4;
            let now_bypass = (clamped - 1.0).abs() < 1e-4;
            self.speed = clamped;
            if was_bypass != now_bypass {
                self.reset_preserve_clock();
            }
        }
    }

    pub fn set_pitch_lock(&mut self, enabled: bool) {
        if self.pitch_lock != enabled {
            self.pitch_lock = enabled;
            self.reset_preserve_clock();
        }
    }

    pub fn reset(&mut self, initial_clock_frames: f64) {
        self.reset_preserve_clock();
        self.clock_source_frames = initial_clock_frames;
    }

    pub fn reset_preserve_clock(&mut self) {
        self.input_buf.clear();
        self.output_buf.clear();
        self.varispeed_pos = 1.0;
        self.ola_tail.fill([0.0, 0.0]);
        self.nat_cont.fill([0.0, 0.0]);
        self.first_grain = true;
        self.src_eof = false;
    }

    fn pull_into_input(&mut self, min_len: usize, pull: &mut dyn FnMut() -> Option<[f32; 2]>) {
        while self.input_buf.len() < min_len && !self.src_eof {
            if let Some(f) = pull() {
                self.input_buf.push_back(sanitize_stereo(f));
            } else {
                self.src_eof = true;
                break;
            }
        }
    }

    fn synthesize_wsola_hop(&mut self, pull: &mut dyn FnMut() -> Option<[f32; 2]>) -> bool {
        let anchor = if self.first_grain { 0 } else { self.wsola_search };
        let ha_nom = ((self.wsola_hs as f64) * (self.speed as f64)).round() as usize;
        let ha_nom = ha_nom.max(1);
        let needed = anchor + self.wsola_search + self.wsola_n + self.wsola_hs;
        self.pull_into_input(needed, pull);

        if self.src_eof && self.input_buf.len() <= anchor {
            return false;
        }

        let best_start = if self.first_grain {
            0usize
        } else {
            let nat_energy: f32 = self
                .nat_cont
                .iter()
                .step_by(2)
                .map(|&[l, r]| {
                    let m = 0.5 * (l + r);
                    m * m
                })
                .sum();

            if nat_energy < 1e-8 {
                anchor
            } else {
                let mut best_offset = anchor;
                let mut best_score = f32::NEG_INFINITY;
                let max_cand = self.input_buf.len().saturating_sub(self.wsola_hs);
                let lo = anchor.saturating_sub(self.wsola_search);
                let hi = (anchor + self.wsola_search).min(max_cand);
                for cand in lo..=hi {
                    let mut dot = 0.0_f32;
                    let mut cand_energy = 0.0_f32;
                    let mut j = 0usize;
                    while j < self.wsola_hs {
                        let [nl, nr] = self.nat_cont[j];
                        let [cl, cr] = self.input_buf.get(cand + j).copied().unwrap_or([0.0, 0.0]);
                        let nm = 0.5 * (nl + nr);
                        let cm = 0.5 * (cl + cr);
                        dot += nm * cm;
                        cand_energy += cm * cm;
                        j += 2;
                    }
                    let score = dot / (cand_energy.sqrt() + 1e-6);
                    if score > best_score {
                        best_score = score;
                        best_offset = cand;
                    }
                }
                best_offset
            }
        };

        for i in 0..self.wsola_hs {
            let s_in = self.input_buf.get(best_start + i).copied().unwrap_or([0.0, 0.0]);
            let w_in = self.hann[i];
            let l = self.ola_tail[i][0] + s_in[0] * w_in;
            let r = self.ola_tail[i][1] + s_in[1] * w_in;
            self.output_buf.push_back(sanitize_stereo([l, r]));

            let s_tail = self
                .input_buf
                .get(best_start + self.wsola_hs + i)
                .copied()
                .unwrap_or([0.0, 0.0]);
            let w_tail = self.hann[self.wsola_hs + i];
            self.ola_tail[i] = [s_tail[0] * w_tail, s_tail[1] * w_tail];
            self.nat_cont[i] = s_tail;
        }

        let to_drop = if self.first_grain {
            self.first_grain = false;
            ha_nom.saturating_sub(self.wsola_search)
        } else {
            ha_nom
        };
        let actual_drop = to_drop.min(self.input_buf.len());
        self.input_buf.drain(..actual_drop);
        true
    }

    /// Produces the next stereo frame at output sample rate, advancing `clock_source_frames`.
    pub fn next_frame(
        &mut self,
        src_sample_rate: u32,
        pull: &mut dyn FnMut() -> Option<[f32; 2]>,
    ) -> Option<[f32; 2]> {
        if let Some(f) = self.output_buf.pop_front() {
            let step = (self.speed as f64) * (src_sample_rate as f64 / self.sample_rate as f64);
            self.clock_source_frames += step;
            return Some(f);
        }

        if (self.speed - 1.0).abs() < 1e-4 {
            let f = pull()?;
            self.clock_source_frames += src_sample_rate as f64 / self.sample_rate as f64;
            return Some(f);
        }

        if self.pitch_lock {
            if !self.synthesize_wsola_hop(pull) {
                return None;
            }
            let f = self.output_buf.pop_front()?;
            let step = (self.speed as f64) * (src_sample_rate as f64 / self.sample_rate as f64);
            self.clock_source_frames += step;
            Some(f)
        } else {
            let need = self.varispeed_pos.floor() as usize + 3;
            self.pull_into_input(need, pull);
            let idx = self.varispeed_pos.floor() as usize;
            if idx + 1 >= self.input_buf.len() && self.src_eof {
                return None;
            }
            if idx >= self.input_buf.len() {
                return None;
            }
            let last = self.input_buf.len() - 1;
            let ym1 = self.input_buf[idx.saturating_sub(1)];
            let y0 = self.input_buf[idx];
            let y1 = self.input_buf[(idx + 1).min(last)];
            let y2 = self.input_buf[(idx + 2).min(last)];
            let frac = (self.varispeed_pos - idx as f64) as f32;
            let l = hermite_4pt(ym1[0], y0[0], y1[0], y2[0], frac);
            let r = hermite_4pt(ym1[1], y0[1], y1[1], y2[1], frac);

            self.varispeed_pos += self.speed as f64;
            while self.varispeed_pos >= 2.0 && !self.input_buf.is_empty() {
                self.input_buf.pop_front();
                self.varispeed_pos -= 1.0;
            }
            let step = (self.speed as f64) * (src_sample_rate as f64 / self.sample_rate as f64);
            self.clock_source_frames += step;
            Some(sanitize_stereo([l, r]))
        }
    }
}

/// Equal-power crossfade gains where `t` in `[0.0, 1.0]`:
/// outgoing = cos(t * pi/2), incoming = sin(t * pi/2).
/// Satisfies `gain_a^2 + gain_b^2 == 1.0`.
#[inline]
pub fn equal_power_gains(t: f32) -> (f32, f32) {
    let clamped = t.clamp(0.0, 1.0);
    let angle = clamped * FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Decides whether an automatic transition between two tracks should crossfade
/// or perform a pure gapless handoff.
pub fn should_crossfade(
    curr_album: &str,
    curr_dur_secs: f64,
    next_album: &str,
    next_dur_secs: f64,
    crossfade_sec: f32,
    skip_same_album: bool,
) -> bool {
    if crossfade_sec <= 0.01 {
        return false;
    }
    let min_dur = 2.0 * f64::from(crossfade_sec);
    if curr_dur_secs > 0.0 && curr_dur_secs < min_dur {
        return false;
    }
    if next_dur_secs > 0.0 && next_dur_secs < min_dur {
        return false;
    }
    if skip_same_album {
        let a = curr_album.trim();
        let b = next_album.trim();
        if !a.is_empty() && a.eq_ignore_ascii_case(b) {
            return false;
        }
    }
    true
}

/// Per-track stereo source adapter with pre-buffered PCM frames and sample-rate alignment.
pub struct DeckTrack {
    src: BoxedSampleSource,
    pub path: PathBuf,
    pub duration_secs: f64,
    pub album: String,
    pub src_channels: u16,
    pub src_sample_rate: u32,
    pub target_sample_rate: u32,
    pub norm_bits: Arc<AtomicU32>,
    pub trim_start_ms: Option<u64>,
    pub trim_end_ms: Option<u64>,
    pub auditioning_outro: bool,
    pre_decoded: VecDeque<[f32; 2]>,
    eof_reached: bool,
    // Linear resampler state (only used when src_sample_rate != target_sample_rate)
    resample_init: bool,
    prev_src_frame: [f32; 2],
    curr_src_frame: [f32; 2],
    resample_frac: f64,
    // Exact source frames consumed at `src_sample_rate`
    pub source_frames_consumed: u64,
    // Optional anti-click fade-in ramp (samples at target rate)
    fade_in_pos: usize,
    fade_in_total: usize,
}

impl DeckTrack {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        src: BoxedSampleSource,
        path: PathBuf,
        duration_secs: f64,
        album: String,
        target_sample_rate: u32,
        norm_bits: Arc<AtomicU32>,
        initial_frame_offset: u64,
        trim_start_ms: Option<u64>,
        trim_end_ms: Option<u64>,
        fade_in_ms: u32,
    ) -> Self {
        let src_channels = src.channels().max(1);
        let src_sample_rate = src.sample_rate().max(8000);
        let target_sr = target_sample_rate.max(8000);
        let fade_in_total = ((fade_in_ms as f64 / 1000.0) * target_sr as f64).round() as usize;

        Self {
            src,
            path,
            duration_secs,
            album,
            src_channels,
            src_sample_rate,
            target_sample_rate: target_sr,
            norm_bits,
            trim_start_ms,
            trim_end_ms,
            auditioning_outro: false,
            pre_decoded: VecDeque::with_capacity(2048),
            eof_reached: false,
            resample_init: false,
            prev_src_frame: [0.0, 0.0],
            curr_src_frame: [0.0, 0.0],
            resample_frac: 0.0,
            source_frames_consumed: initial_frame_offset,
            fade_in_pos: 0,
            fade_in_total,
        }
    }

    pub fn arm_fade_in(&mut self, fade_ms: u32) {
        let total = ((fade_ms as f64 / 1000.0) * self.target_sample_rate as f64).round() as usize;
        self.fade_in_pos = 0;
        self.fade_in_total = total;
    }

    /// Reads one raw stereo frame directly from `self.src`, converting mono/multichannel cleanly.
    fn pull_raw_src_frame(&mut self) -> Option<[f32; 2]> {
        if self.eof_reached {
            return None;
        }
        let ch = self.src_channels as usize;
        let norm = f32::from_bits(self.norm_bits.load(Ordering::Relaxed));
        if ch == 1 {
            let s = match self.src.next() {
                Some(v) => v,
                None => {
                    self.eof_reached = true;
                    return None;
                }
            };
            let v = if s.is_finite() { (s * norm).clamp(-1.0, 1.0) } else { 0.0 };
            return Some([v, v]);
        }
        let l = match self.src.next() {
            Some(v) => v,
            None => {
                self.eof_reached = true;
                return None;
            }
        };
        let r = self.src.next().unwrap_or(l);
        for _ in 2..ch {
            let _ = self.src.next();
        }
        let fl = if l.is_finite() { (l * norm).clamp(-1.0, 1.0) } else { 0.0 };
        let fr = if r.is_finite() { (r * norm).clamp(-1.0, 1.0) } else { 0.0 };
        Some([fl, fr])
    }

    /// Pulls a stereo frame at `self.src_sample_rate` (draining pre-decoded buffer first).
    fn next_native_frame(&mut self) -> Option<[f32; 2]> {
        if let Some(f) = self.pre_decoded.pop_front() {
            self.source_frames_consumed += 1;
            return Some(f);
        }
        let f = self.pull_raw_src_frame()?;
        self.source_frames_consumed += 1;
        Some(f)
    }

    /// Pre-decodes up to `frames` stereo frames into memory so Deck B splices without disk stall.
    pub fn prebuffer(&mut self, frames: usize) {
        while self.pre_decoded.len() < frames && !self.eof_reached {
            if let Some(f) = self.pull_raw_src_frame() {
                self.pre_decoded.push_back(f);
            } else {
                break;
            }
        }
    }

    /// Re-centers the source clock on in-place seek.
    pub fn seek_in_place(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.src.try_seek(pos)?;
        self.pre_decoded.clear();
        self.eof_reached = false;
        self.resample_init = false;
        self.resample_frac = 0.0;
        self.source_frames_consumed =
            (pos.as_secs_f64() * self.src_sample_rate as f64).round() as u64;
        self.arm_fade_in(10);
        Ok(())
    }

    /// Current playback position in milliseconds based on consumed source frames.
    #[inline]
    pub fn position_ms(&self) -> u64 {
        ((self.source_frames_consumed as f64 / self.src_sample_rate as f64) * 1000.0).round() as u64
    }

    /// Pulls one stereo frame aligned to `self.target_sample_rate`.
    /// When `src_sample_rate == target_sample_rate`, bypasses interpolation completely (1:1).
    pub fn next_target_frame(&mut self) -> Option<[f32; 2]> {
        if let Some(end_ms) = self.trim_end_ms {
            if !self.auditioning_outro && self.position_ms() >= end_ms {
                return None;
            }
        }

        let mut frame = if self.src_sample_rate == self.target_sample_rate {
            self.next_native_frame()?
        } else {
            if !self.resample_init {
                let first = self.next_native_frame()?;
                let second = self.next_native_frame().unwrap_or(first);
                self.prev_src_frame = first;
                self.curr_src_frame = second;
                self.resample_frac = 0.0;
                self.resample_init = true;
            }

            let step = self.src_sample_rate as f64 / self.target_sample_rate as f64;
            while self.resample_frac >= 1.0 {
                self.resample_frac -= 1.0;
                self.prev_src_frame = self.curr_src_frame;
                self.curr_src_frame = self.next_native_frame()?;
            }
            let frac = self.resample_frac as f32;
            let l = self.prev_src_frame[0]
                + (self.curr_src_frame[0] - self.prev_src_frame[0]) * frac;
            let r = self.prev_src_frame[1]
                + (self.curr_src_frame[1] - self.prev_src_frame[1]) * frac;
            self.resample_frac += step;
            [l, r]
        };

        if self.fade_in_pos < self.fade_in_total {
            let g = (self.fade_in_pos as f32 + 1.0) / self.fade_in_total as f32;
            frame[0] *= g;
            frame[1] *= g;
            self.fade_in_pos += 1;
        }

        Some(frame)
    }
}

struct OutgoingFade {
    deck: DeckTrack,
    pos_frames: usize,
    total_frames: usize,
    equal_power: bool,
}

impl OutgoingFade {
    fn next_gain_and_frame(&mut self) -> Option<(f32, [f32; 2])> {
        if self.pos_frames >= self.total_frames {
            return None;
        }
        let frame = self.deck.next_target_frame()?;
        let t = (self.pos_frames as f32) / (self.total_frames.max(1) as f32);
        let gain = if self.equal_power {
            equal_power_gains(t).0
        } else {
            (1.0 - t).max(0.0)
        };
        self.pos_frames += 1;
        Some((gain, frame))
    }
}

/// Shared continuous mixer core supporting Deck A, pre-buffered Deck B,
/// zero-silence gapless splicing, equal-power crossfade, and anti-click skips.
pub struct MixerInner {
    pub target_sample_rate: u32,
    pub deck_a: Option<DeckTrack>,
    pub deck_b: Option<DeckTrack>,
    outgoing: Option<OutgoingFade>,
    pub incoming_fade_frames_left: usize,
    pub incoming_fade_total_frames: usize,
    pub crossfade_sec: f32,
    pub crossfade_skip_same_album: bool,
    pub gapless: bool,
    // Shared state readable without heavy locks by UI/engine
    pub played_source_frames: Arc<AtomicU64>,
    pub source_sample_rate: Arc<AtomicU32>,
    pub deck_advanced: Arc<AtomicBool>,
    pub crossfading: Arc<AtomicBool>,
    pub finished: Arc<AtomicBool>,
    pub speed_pitch: SpeedPitchProcessor,
}

impl MixerInner {
    pub fn new(
        target_sample_rate: u32,
        played_source_frames: Arc<AtomicU64>,
        source_sample_rate: Arc<AtomicU32>,
    ) -> Self {
        let sr = target_sample_rate.max(8000);
        Self {
            target_sample_rate: sr,
            deck_a: None,
            deck_b: None,
            outgoing: None,
            incoming_fade_frames_left: 0,
            incoming_fade_total_frames: 0,
            crossfade_sec: 0.0,
            crossfade_skip_same_album: true,
            gapless: true,
            played_source_frames,
            source_sample_rate,
            deck_advanced: Arc::new(AtomicBool::new(false)),
            crossfading: Arc::new(AtomicBool::new(false)),
            finished: Arc::new(AtomicBool::new(false)),
            speed_pitch: SpeedPitchProcessor::new(sr),
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        let was_one = (self.speed_pitch.speed() - 1.0).abs() < 1e-4;
        self.speed_pitch.set_speed(speed);
        let now_one = (self.speed_pitch.speed() - 1.0).abs() < 1e-4;
        if was_one && !now_one {
            let cur = self.played_source_frames.load(Ordering::Relaxed) as f64;
            self.speed_pitch.clock_source_frames = cur;
        }
        if let Some(ref mut a) = self.deck_a {
            a.arm_fade_in(8);
        }
    }

    pub fn set_pitch_lock(&mut self, enabled: bool) {
        self.speed_pitch.set_pitch_lock(enabled);
        if let Some(ref mut a) = self.deck_a {
            a.arm_fade_in(8);
        }
    }

    pub fn install_deck_a(
        &mut self,
        deck: DeckTrack,
        crossfade_secs: f32,
        anti_click_ms: u32,
    ) -> (Option<DeckTrack>, Option<DeckTrack>, Option<DeckTrack>) {
        let displaced_b = self.deck_b.take();
        let mut displaced_a = None;
        let displaced_out;
        self.finished.store(false, Ordering::Release);
        self.deck_advanced.store(false, Ordering::Release);

        if let Some(prev) = self.deck_a.take() {
            if crossfade_secs > 0.01 {
                let total = (crossfade_secs * self.target_sample_rate as f32).round() as usize;
                displaced_out = self
                    .outgoing
                    .replace(OutgoingFade {
                        deck: prev,
                        pos_frames: 0,
                        total_frames: total.max(1),
                        equal_power: true,
                    })
                    .map(|o| o.deck);
                self.incoming_fade_total_frames = total.max(1);
                self.incoming_fade_frames_left = total.max(1);
                self.crossfading.store(true, Ordering::Release);
            } else if anti_click_ms > 0 {
                let total = ((anti_click_ms as f32 / 1000.0) * self.target_sample_rate as f32)
                    .round() as usize;
                if total > 0 {
                    displaced_out = self
                        .outgoing
                        .replace(OutgoingFade {
                            deck: prev,
                            pos_frames: 0,
                            total_frames: total,
                            equal_power: false,
                        })
                        .map(|o| o.deck);
                } else {
                    displaced_a = Some(prev);
                    displaced_out = self.outgoing.take().map(|o| o.deck);
                }
                self.incoming_fade_total_frames = 0;
                self.incoming_fade_frames_left = 0;
                self.crossfading.store(false, Ordering::Release);
            } else {
                displaced_a = Some(prev);
                displaced_out = self.outgoing.take().map(|o| o.deck);
                self.crossfading.store(false, Ordering::Release);
            }
        } else {
            displaced_out = self.outgoing.take().map(|o| o.deck);
            self.incoming_fade_total_frames = 0;
            self.incoming_fade_frames_left = 0;
            self.crossfading.store(false, Ordering::Release);
        }

        self.source_sample_rate
            .store(deck.src_sample_rate, Ordering::Release);
        self.played_source_frames
            .store(deck.source_frames_consumed, Ordering::Release);
        self.speed_pitch
            .set_target_sample_rate(self.target_sample_rate);
        self.speed_pitch.reset(deck.source_frames_consumed as f64);
        self.deck_a = Some(deck);
        (displaced_a, displaced_b, displaced_out)
    }

    /// Swaps in a pre-buffered Deck B without performing disk I/O under the mixer mutex.
    /// Callers should invoke `deck.prebuffer(2048)` before acquiring the lock.
    pub fn install_deck_b(&mut self, deck: DeckTrack) -> Option<DeckTrack> {
        self.deck_b.replace(deck)
    }

    pub fn clear_deck_b(&mut self) -> Option<DeckTrack> {
        // Returning DeckTrack lets callers close its underlying File outside the mixer mutex
        self.deck_b.take()
    }

    pub fn clear_all(&mut self) -> (Option<DeckTrack>, Option<DeckTrack>, Option<DeckTrack>) {
        let a = self.deck_a.take();
        let b = self.deck_b.take();
        let out = self.outgoing.take().map(|o| o.deck);
        self.incoming_fade_frames_left = 0;
        self.incoming_fade_total_frames = 0;
        self.crossfading.store(false, Ordering::Release);
        self.deck_advanced.store(false, Ordering::Release);
        self.speed_pitch.reset(0.0);
        (a, b, out)
    }

    fn promote_deck_b_internal(&mut self) -> bool {
        let Some(next_deck) = self.deck_b.take() else {
            return false;
        };
        self.source_sample_rate
            .store(next_deck.src_sample_rate, Ordering::Release);
        self.played_source_frames
            .store(next_deck.source_frames_consumed, Ordering::Release);
        self.speed_pitch
            .reset(next_deck.source_frames_consumed as f64);
        self.deck_a = Some(next_deck);
        self.deck_advanced.store(true, Ordering::Release);
        true
    }

    /// Generates the next stereo frame across active decks and fades.
    /// Returns `None` only when no active audio or fade tail remains.
    pub fn next_stereo_frame(&mut self) -> Option<[f32; 2]> {
        // Check automatic natural-end equal-power crossfade trigger into pre-buffered Deck B
        if self.outgoing.is_none() && self.crossfade_sec > 0.01 {
            if let (Some(ref a), Some(ref b)) = (&self.deck_a, &self.deck_b) {
                if should_crossfade(
                    &a.album,
                    a.duration_secs,
                    &b.album,
                    b.duration_secs,
                    self.crossfade_sec,
                    self.crossfade_skip_same_album,
                ) {
                    let end_ms = if !a.auditioning_outro {
                        a.trim_end_ms
                            .unwrap_or((a.duration_secs * 1000.0).round() as u64)
                    } else {
                        (a.duration_secs * 1000.0).round() as u64
                    };
                    let cf_ms = (self.crossfade_sec * 1000.0).round() as u64;
                    if end_ms > cf_ms && a.position_ms() >= end_ms - cf_ms {
                        let total =
                            (self.crossfade_sec * self.target_sample_rate as f32).round() as usize;
                        if let Some(prev) = self.deck_a.take() {
                            self.outgoing = Some(OutgoingFade {
                                deck: prev,
                                pos_frames: 0,
                                total_frames: total.max(1),
                                equal_power: true,
                            });
                            self.incoming_fade_total_frames = total.max(1);
                            self.incoming_fade_frames_left = total.max(1);
                            self.crossfading.store(true, Ordering::Release);
                            self.promote_deck_b_internal();
                        }
                    }
                }
            }
        }

        let mut frame_a: Option<[f32; 2]> = None;
        self.speed_pitch
            .set_target_sample_rate(self.target_sample_rate);
        if self.deck_a.is_some() {
            if self.speed_pitch.is_bypass() {
                if let Some(ref mut a) = self.deck_a {
                    match a.next_target_frame() {
                        Some(f) => {
                            self.played_source_frames
                                .store(a.source_frames_consumed, Ordering::Relaxed);
                            self.speed_pitch.clock_source_frames = a.source_frames_consumed as f64;
                            frame_a = Some(f);
                        }
                        None => {
                            if self.promote_deck_b_internal() {
                                if let Some(ref mut new_a) = self.deck_a {
                                    if let Some(f) = new_a.next_target_frame() {
                                        self.played_source_frames
                                            .store(new_a.source_frames_consumed, Ordering::Relaxed);
                                        self.speed_pitch.clock_source_frames =
                                            new_a.source_frames_consumed as f64;
                                        frame_a = Some(f);
                                    }
                                }
                            } else {
                                self.deck_a = None;
                            }
                        }
                    }
                }
            } else {
                let deck_a = &mut self.deck_a;
                let deck_b = &mut self.deck_b;
                let source_sr_atomic = &self.source_sample_rate;
                let deck_advanced_atomic = &self.deck_advanced;
                let played_frames_atomic = &self.played_source_frames;
                let speed_pitch = &mut self.speed_pitch;
                let src_sr = deck_a
                    .as_ref()
                    .map(|a| a.src_sample_rate)
                    .unwrap_or(self.target_sample_rate);
                let mut promoted_clock: Option<f64> = None;
                let mut pull = || -> Option<[f32; 2]> {
                    if let Some(ref mut a) = deck_a {
                        if let Some(f) = a.next_target_frame() {
                            return Some(f);
                        }
                    }
                    if let Some(next_deck) = deck_b.take() {
                        source_sr_atomic.store(next_deck.src_sample_rate, Ordering::Release);
                        played_frames_atomic
                            .store(next_deck.source_frames_consumed, Ordering::Release);
                        promoted_clock = Some(next_deck.source_frames_consumed as f64);
                        *deck_a = Some(next_deck);
                        deck_advanced_atomic.store(true, Ordering::Release);
                        if let Some(ref mut new_a) = deck_a {
                            return new_a.next_target_frame();
                        }
                    } else {
                        *deck_a = None;
                    }
                    None
                };
                if let Some(f) = speed_pitch.next_frame(src_sr, &mut pull) {
                    if let Some(reset_c) = promoted_clock {
                        speed_pitch.clock_source_frames = reset_c;
                    }
                    let clock = speed_pitch.clock_source_frames.round().max(0.0) as u64;
                    played_frames_atomic.store(clock, Ordering::Relaxed);
                    frame_a = Some(f);
                }
            }
        }

        // Apply incoming crossfade curve if crossfade active
        if let Some(mut fa) = frame_a {
            if self.incoming_fade_frames_left > 0 {
                let done = self
                    .incoming_fade_total_frames
                    .saturating_sub(self.incoming_fade_frames_left);
                let t = done as f32 / self.incoming_fade_total_frames.max(1) as f32;
                let in_gain = equal_power_gains(t).1;
                fa[0] *= in_gain;
                fa[1] *= in_gain;
                self.incoming_fade_frames_left -= 1;
            }

            if let Some(ref mut out) = self.outgoing {
                if let Some((out_gain, fb)) = out.next_gain_and_frame() {
                    let l = (fa[0] + fb[0] * out_gain).clamp(-1.0, 1.0);
                    let r = (fa[1] + fb[1] * out_gain).clamp(-1.0, 1.0);
                    return Some([l, r]);
                } else {
                    self.outgoing = None;
                    self.crossfading.store(false, Ordering::Release);
                }
            }
            return Some(fa);
        }

        if let Some(ref mut out) = self.outgoing {
            if let Some((out_gain, fb)) = out.next_gain_and_frame() {
                return Some([
                    (fb[0] * out_gain).clamp(-1.0, 1.0),
                    (fb[1] * out_gain).clamp(-1.0, 1.0),
                ]);
            }
            self.outgoing = None;
            self.crossfading.store(false, Ordering::Release);
        }

        self.finished.store(true, Ordering::Release);
        None
    }
}

/// Stereo frames pulled per `try_lock()` into `ContinuousMixerSource`'s local RT buffer.
/// 128 stereo frames = 256 interleaved f32 samples (~1.33 ms at 96 kHz, ~2.67 ms at 48 kHz).
const MIXER_RT_BLOCK_SAMPLES: usize = 256;
/// Brief silence slice (16 stereo frames) emitted when the UI thread momentarily holds the mixer mutex.
const MIXER_CONTENTION_SILENCE_SAMPLES: usize = 32;

/// Rodio `Source<Item = f32>` adapter wrapping `Arc<Mutex<MixerInner>>`.
/// Uses batched `try_lock()` pulls so the real-time audio callback never blocks on UI-thread swaps.
pub struct ContinuousMixerSource {
    inner: Arc<Mutex<MixerInner>>,
    sample_rate: u32,
    dsp_bridge: Option<Arc<PluginDspBridge>>,
    block: [f32; MIXER_RT_BLOCK_SAMPLES],
    block_pos: usize,
    block_len: usize,
}

impl ContinuousMixerSource {
    pub fn new(inner: Arc<Mutex<MixerInner>>) -> Self {
        Self::new_with_dsp(inner, None)
    }

    pub fn new_with_dsp(
        inner: Arc<Mutex<MixerInner>>,
        dsp_bridge: Option<Arc<PluginDspBridge>>,
    ) -> Self {
        let sample_rate = inner
            .lock()
            .map(|m| m.target_sample_rate)
            .unwrap_or(48_000);
        Self {
            inner,
            sample_rate,
            dsp_bridge,
            block: [0.0; MIXER_RT_BLOCK_SAMPLES],
            block_pos: 0,
            block_len: 0,
        }
    }
}

impl Iterator for ContinuousMixerSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.block_pos < self.block_len {
            let s = self.block[self.block_pos];
            self.block_pos += 1;
            return Some(s);
        }

        let (filled, sr) = match self.inner.try_lock() {
            Ok(mut guard) => {
                let sr = guard.target_sample_rate;
                let mut idx = 0usize;
                while idx + 1 < self.block.len() {
                    if let Some(frame) = guard.next_stereo_frame() {
                        self.block[idx] = frame[0];
                        self.block[idx + 1] = frame[1];
                        idx += 2;
                    } else {
                        break;
                    }
                }
                (idx, sr)
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                // Never block the real-time audio callback or falsely trigger EOF on brief UI lock contention.
                self.block[..MIXER_CONTENTION_SILENCE_SAMPLES].fill(0.0);
                self.block_pos = 1;
                self.block_len = MIXER_CONTENTION_SILENCE_SAMPLES;
                return Some(0.0);
            }
            Err(std::sync::TryLockError::Poisoned(_)) => return None,
        };

        if filled == 0 {
            return None;
        }

        self.sample_rate = sr;
        if let Some(ref bridge) = self.dsp_bridge {
            if bridge.should_process() {
                bridge.process_interleaved_rt(&mut self.block[..filled], filled / 2, 2, sr);
            }
        }
        self.block_pos = 1;
        self.block_len = filled;
        Some(self.block[0])
    }
}

impl Source for ContinuousMixerSource {
    #[inline]
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    #[inline]
    fn channels(&self) -> u16 {
        2
    }

    #[inline]
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let mut guard = self.inner.lock().map_err(|_| rodio::source::SeekError::NotSupported {
            underlying_source: "ContinuousMixerSource::lock",
        })?;
        guard.clear_deck_b();
        guard.outgoing = None;
        guard.crossfading.store(false, Ordering::Release);
        if let Some(ref mut a) = guard.deck_a {
            a.seek_in_place(pos)?;
            let frames = a.source_frames_consumed;
            guard
                .played_source_frames
                .store(frames, Ordering::Release);
            guard.speed_pitch.reset(frames as f64);
            self.block_pos = 0;
            self.block_len = 0;
            Ok(())
        } else {
            Err(rodio::source::SeekError::NotSupported {
                underlying_source: "ContinuousMixerSource::no_active_deck",
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    struct ConstStereoSource {
        value: f32,
        frames_left: usize,
        sr: u32,
        phase: usize,
    }

    impl ConstStereoSource {
        fn boxed(value: f32, frames: usize, sr: u32) -> BoxedSampleSource {
            Box::new(Self {
                value,
                frames_left: frames,
                sr,
                phase: 0,
            })
        }
    }

    impl Iterator for ConstStereoSource {
        type Item = f32;
        fn next(&mut self) -> Option<Self::Item> {
            if self.frames_left == 0 {
                return None;
            }
            self.phase += 1;
            if self.phase == 2 {
                self.phase = 0;
                self.frames_left -= 1;
            }
            Some(self.value)
        }
    }

    impl Source for ConstStereoSource {
        fn current_frame_len(&self) -> Option<usize> {
            Some(self.frames_left * 2)
        }
        fn channels(&self) -> u16 {
            2
        }
        fn sample_rate(&self) -> u32 {
            self.sr
        }
        fn total_duration(&self) -> Option<Duration> {
            Some(Duration::from_secs_f64(self.frames_left as f64 / self.sr as f64))
        }
    }

    #[test]
    fn test_zero_silence_gapless_splice_a_to_b() {
        let frames_counter = Arc::new(AtomicU64::new(0));
        let sr_atomic = Arc::new(AtomicU32::new(48_000));
        let norm = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let mut mixer = MixerInner::new(48_000, frames_counter.clone(), sr_atomic);

        let deck_a = DeckTrack::new(
            ConstStereoSource::boxed(0.5, 500, 48_000),
            PathBuf::from("a.flac"),
            1.0,
            "Album A".to_string(),
            48_000,
            norm.clone(),
            0,
            None,
            None,
            0,
        );
        let deck_b = DeckTrack::new(
            ConstStereoSource::boxed(-0.5, 500, 48_000),
            PathBuf::from("b.flac"),
            1.0,
            "Album A".to_string(),
            48_000,
            norm,
            0,
            None,
            None,
            0,
        );

        mixer.install_deck_a(deck_a, 0.0, 0);
        mixer.install_deck_b(deck_b);

        for i in 0..500 {
            let f = mixer.next_stereo_frame().expect("deck A frame");
            assert_eq!(f, [0.5, 0.5], "mismatch at frame {i}");
        }
        assert!(!mixer.deck_advanced.load(Ordering::Acquire));

        // Sample 500 MUST immediately be Deck B (-0.5) with ZERO zero-filled frames!
        let splice = mixer.next_stereo_frame().expect("deck B frame 0");
        assert_eq!(splice, [-0.5, -0.5]);
        assert!(mixer.deck_advanced.swap(false, Ordering::AcqRel));
        assert_eq!(frames_counter.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn test_equal_power_crossfade_constant_energy_and_short_clamp() {
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let (ga, gb) = equal_power_gains(t);
            let power = ga * ga + gb * gb;
            assert!((power - 1.0).abs() < 1e-5, "power drift at t={t}: {power}");
        }

        // Tracks shorter than 2 * crossfade_sec must skip crossfade safely
        assert!(!should_crossfade("A", 5.0, "B", 120.0, 4.0, true));
        assert!(!should_crossfade("A", 120.0, "B", 6.0, 4.0, true));
        assert!(should_crossfade("A", 20.0, "B", 20.0, 4.0, true));
    }

    #[test]
    fn test_same_album_crossfade_skip_logic() {
        assert!(!should_crossfade("Discovery", 200.0, "Discovery", 210.0, 4.0, true));
        assert!(should_crossfade("Discovery", 200.0, "Discovery", 210.0, 4.0, false));
        assert!(should_crossfade("Discovery", 200.0, "Homework", 210.0, 4.0, true));
        // Empty album metadata falls back to allowing crossfade
        assert!(should_crossfade("", 200.0, "", 210.0, 4.0, true));
    }

    #[test]
    fn test_clear_deck_b_releases_prequeued_slot() {
        let frames_counter = Arc::new(AtomicU64::new(0));
        let sr_atomic = Arc::new(AtomicU32::new(48_000));
        let norm = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let mut mixer = MixerInner::new(48_000, frames_counter, sr_atomic);

        let deck_b = DeckTrack::new(
            ConstStereoSource::boxed(0.25, 4096, 48_000),
            PathBuf::from(Path::new("locked_next.flac")),
            1.0,
            "Album".to_string(),
            48_000,
            norm,
            0,
            None,
            None,
            0,
        );
        mixer.install_deck_b(deck_b);
        assert!(mixer.deck_b.is_some());
        mixer.clear_deck_b();
        assert!(mixer.deck_b.is_none());
    }

    #[test]
    fn test_speed_pitch_processor_1x_bypass_identity() {
        let sr = 44_100;
        let input: Vec<[f32; 2]> = (0..1000)
            .map(|i| {
                let t = i as f32 * 0.037;
                [t.sin() * 0.7, (t * 1.3).cos() * 0.6]
            })
            .collect();

        for pitch_lock in [true, false] {
            let mut proc = SpeedPitchProcessor::new(sr);
            proc.set_pitch_lock(pitch_lock);
            proc.set_speed(1.0);
            assert!(proc.is_bypass());

            let mut idx = 0;
            let mut pull = || -> Option<[f32; 2]> {
                let item = input.get(idx).copied();
                idx += 1;
                item
            };
            let mut out = Vec::new();
            while let Some(f) = proc.next_frame(sr, &mut pull) {
                out.push(f);
            }
            assert_eq!(out, input, "1.0x bypass must be bit-identical");
            assert_eq!(proc.clock_source_frames.round() as usize, input.len());
        }
    }

    #[test]
    fn test_speed_pitch_processor_varispeed_and_wsola_scaling_and_stability() {
        let sr = 48_000;
        let num_frames = 12_000usize;
        let input: Vec<[f32; 2]> = (0..num_frames)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32 / sr as f32);
                [phase.sin() * 0.8, phase.cos() * 0.8]
            })
            .collect();

        for pitch_lock in [false, true] {
            for (speed, min_ratio, max_ratio) in [(0.50_f32, 1.75, 2.25), (2.00_f32, 0.40, 0.65)] {
                let mut proc = SpeedPitchProcessor::new(sr);
                proc.set_pitch_lock(pitch_lock);
                proc.set_speed(speed);

                let mut idx = 0;
                let mut pull = || -> Option<[f32; 2]> {
                    let item = input.get(idx).copied();
                    idx += 1;
                    item
                };
                let mut out = Vec::new();
                while let Some(f) = proc.next_frame(sr, &mut pull) {
                    assert!(f[0].is_finite() && f[1].is_finite());
                    assert!(f[0].abs() <= 1.05 && f[1].abs() <= 1.05);
                    out.push(f);
                }

                let ratio = out.len() as f64 / num_frames as f64;
                assert!(
                    ratio >= min_ratio && ratio <= max_ratio,
                    "pitch_lock={pitch_lock}, speed={speed}: unexpected output ratio {ratio:.3} ({} frames)",
                    out.len()
                );
                let expected_clock = (out.len() as f64) * (speed as f64);
                assert!(
                    (proc.clock_source_frames - expected_clock).abs() < 2.0,
                    "clock drift: got {}, expected {expected_clock}",
                    proc.clock_source_frames
                );
            }
        }
    }

    #[test]
    fn test_continuous_mixer_source_returns_silence_without_blocking_on_contention() {
        let sr = 96_000;
        let norm = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let mixer = Arc::new(Mutex::new(MixerInner::new(
            sr,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicU32::new(sr)),
        )));

        let mut deck_a = DeckTrack::new(
            ConstStereoSource::boxed(0.6, 512, sr),
            PathBuf::from("hires_a.flac"),
            10.0,
            "Album".to_string(),
            sr,
            norm,
            0,
            None,
            None,
            0,
        );
        deck_a.prebuffer(256);
        {
            let mut guard = mixer.lock().unwrap();
            let _ = guard.install_deck_a(deck_a, 0.0, 0);
        }

        let mut source = ContinuousMixerSource::new(mixer.clone());

        // Hold mixer mutex on the current thread: next() must return silence immediately (no deadlock)
        let held = mixer.lock().unwrap();
        for _ in 0..MIXER_CONTENTION_SILENCE_SAMPLES {
            assert_eq!(source.next(), Some(0.0));
        }
        drop(held);

        // Once released, next() pulls real batched samples seamlessly
        let first_real = source.next().expect("audio resumes after contention");
        assert!(
            (first_real - 0.6).abs() < 1e-4,
            "expected real 96kHz sample ~0.6, got {first_real}"
        );
    }

    #[test]
    fn test_continuous_mixer_source_batched_hires_gapless_and_crossfade() {
        let sr = 96_000;
        let norm = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let inner = MixerInner::new(
            sr,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicU32::new(sr)),
        );
        let deck_advanced = inner.deck_advanced.clone();
        let mixer = Arc::new(Mutex::new(inner));

        let deck_a = DeckTrack::new(
            ConstStereoSource::boxed(0.4, 300, sr),
            PathBuf::from("hires_a.flac"),
            300.0 / sr as f64,
            "Album A".to_string(),
            sr,
            norm.clone(),
            0,
            None,
            None,
            0,
        );
        let mut deck_b = DeckTrack::new(
            ConstStereoSource::boxed(0.8, 300, sr),
            PathBuf::from("hires_b.flac"),
            300.0 / sr as f64,
            "Album B".to_string(),
            sr,
            norm,
            0,
            None,
            None,
            0,
        );
        deck_b.prebuffer(300);
        {
            let mut guard = mixer.lock().unwrap();
            guard.gapless = true;
            guard.crossfade_sec = 0.0;
            let _ = guard.install_deck_a(deck_a, 0.0, 0);
            let _ = guard.install_deck_b(deck_b);
        }

        let mut source = ContinuousMixerSource::new(mixer.clone());
        let samples: Vec<f32> = (&mut source).take(1200).collect();
        assert_eq!(samples.len(), 1200, "all 600 stereo frames across Deck A + B must play");
        assert!(deck_advanced.load(Ordering::Acquire), "Deck B should have been promoted gaplessly");
        assert!((samples[0] - 0.4).abs() < 1e-4);
        assert!((samples[samples.len() - 1] - 0.8).abs() < 1e-4);
        assert_eq!(source.next(), None, "EOF must be signaled cleanly after Deck B finishes");
    }
}
