// Minimal reference native DSP library implementing Eclipse's `eclipse_dsp_v1` C ABI.
//
// Build (Windows):
//   rustc --crate-type cdylib -O lib.rs -o eclipse_tilt_dsp.dll
// Build (Linux):
//   rustc --crate-type cdylib -O lib.rs -o libeclipse_tilt_dsp.so
// Build (macOS):
//   rustc --crate-type cdylib -O lib.rs -o libeclipse_tilt_dsp.dylib
//
// Parameters are assigned in alphabetical `[settings.<key>]` order:
//   index 0 -> `gain_db` (-12.0 .. +6.0 dB)
//   index 1 -> `tilt`    (-1.0 .. +1.0)

use std::ffi::c_void;

#[repr(C)]
pub struct EclipseDspV1Descriptor {
    pub abi_version: u32,
    pub param_count: u32,
    pub create: extern "C" fn(sample_rate: u32, channels: u16) -> *mut c_void,
    pub destroy: extern "C" fn(instance: *mut c_void),
    pub reset: extern "C" fn(instance: *mut c_void, sample_rate: u32, channels: u16),
    pub set_param: extern "C" fn(instance: *mut c_void, index: u32, value: f32),
    pub process_interleaved:
        extern "C" fn(instance: *mut c_void, samples: *mut f32, frames: u32, channels: u16),
}

struct TiltState {
    gain_db: f32,
    tilt: f32,
    lp_prev: [f32; 8],
}

extern "C" fn dsp_create(_sample_rate: u32, _channels: u16) -> *mut c_void {
    Box::into_raw(Box::new(TiltState {
        gain_db: 0.0,
        tilt: 0.0,
        lp_prev: [0.0; 8],
    }))
    .cast()
}

extern "C" fn dsp_destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            let _ = Box::from_raw(instance.cast::<TiltState>());
        }
    }
}

extern "C" fn dsp_reset(instance: *mut c_void, _sample_rate: u32, _channels: u16) {
    if !instance.is_null() {
        let st = unsafe { &mut *instance.cast::<TiltState>() };
        st.lp_prev = [0.0; 8];
    }
}

extern "C" fn dsp_set_param(instance: *mut c_void, index: u32, value: f32) {
    if instance.is_null() || !value.is_finite() {
        return;
    }
    let st = unsafe { &mut *instance.cast::<TiltState>() };
    match index {
        0 => st.gain_db = value.clamp(-24.0, 12.0),
        1 => st.tilt = value.clamp(-1.0, 1.0),
        _ => {}
    }
}

extern "C" fn dsp_process(instance: *mut c_void, samples: *mut f32, frames: u32, channels: u16) {
    if instance.is_null() || samples.is_null() || channels == 0 {
        return;
    }
    let st = unsafe { &mut *instance.cast::<TiltState>() };
    let ch = (channels as usize).min(8);
    let total = frames as usize * channels as usize;
    let slice = unsafe { std::slice::from_raw_parts_mut(samples, total) };
    let lin_gain = 10.0f32.powf(st.gain_db / 20.0);

    for frame in slice.chunks_exact_mut(channels as usize) {
        for c in 0..ch {
            let dry = frame[c];
            st.lp_prev[c] = st.lp_prev[c] * 0.85 + dry * 0.15;
            let low = st.lp_prev[c];
            let high = dry - low;
            let tilted = dry + (low - high) * (st.tilt * 0.35);
            frame[c] = tilted * lin_gain;
        }
    }
}

static DESCRIPTOR: EclipseDspV1Descriptor = EclipseDspV1Descriptor {
    abi_version: 1,
    param_count: 2,
    create: dsp_create,
    destroy: dsp_destroy,
    reset: dsp_reset,
    set_param: dsp_set_param,
    process_interleaved: dsp_process,
};

#[no_mangle]
pub extern "C" fn eclipse_dsp_v1_descriptor() -> *const EclipseDspV1Descriptor {
    &DESCRIPTOR
}
