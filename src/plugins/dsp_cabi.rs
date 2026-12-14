use crate::plugins::dsp_loader::{AtomicParamBank, DspProcessor, MAX_DSP_PARAMS};
use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

pub const ECLIPSE_DSP_ABI_VERSION: u32 = 1;
pub const ECLIPSE_DSP_DESCRIPTOR_SYMBOL: &[u8] = b"eclipse_dsp_v1_descriptor\0";

/// Minimal `#[repr(C)]` vtable exported by `eclipse_dsp_v1_descriptor()`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EclipseDspV1Descriptor {
    pub abi_version: u32,
    pub param_count: u32,
    pub create: Option<unsafe extern "C" fn(sample_rate: u32, channels: u16) -> *mut c_void>,
    pub destroy: Option<unsafe extern "C" fn(instance: *mut c_void)>,
    pub reset: Option<unsafe extern "C" fn(instance: *mut c_void, sample_rate: u32, channels: u16)>,
    pub set_param: Option<unsafe extern "C" fn(instance: *mut c_void, index: u32, value: f32)>,
    pub process_interleaved: Option<
        unsafe extern "C" fn(
            instance: *mut c_void,
            samples: *mut f32,
            frames: u32,
            channels: u16,
        ),
    >,
}

/// Validated non-null function pointers copied from [`EclipseDspV1Descriptor`].
#[derive(Clone, Copy)]
pub struct ValidatedDspV1 {
    pub param_count: usize,
    pub create: unsafe extern "C" fn(sample_rate: u32, channels: u16) -> *mut c_void,
    pub destroy: unsafe extern "C" fn(instance: *mut c_void),
    pub reset: unsafe extern "C" fn(instance: *mut c_void, sample_rate: u32, channels: u16),
    pub set_param: unsafe extern "C" fn(instance: *mut c_void, index: u32, value: f32),
    pub process_interleaved:
        unsafe extern "C" fn(instance: *mut c_void, samples: *mut f32, frames: u32, channels: u16),
}

pub fn validate_descriptor(desc: &EclipseDspV1Descriptor) -> Result<ValidatedDspV1, String> {
    if desc.abi_version != ECLIPSE_DSP_ABI_VERSION {
        return Err(format!(
            "Unsupported native DSP ABI version {} (expected {})",
            desc.abi_version, ECLIPSE_DSP_ABI_VERSION
        ));
    }
    if desc.param_count as usize > MAX_DSP_PARAMS {
        return Err(format!(
            "Native DSP param_count {} exceeds limit {}",
            desc.param_count, MAX_DSP_PARAMS
        ));
    }
    Ok(ValidatedDspV1 {
        param_count: desc.param_count as usize,
        create: desc
            .create
            .ok_or_else(|| "Native DSP descriptor missing 'create' fn".to_string())?,
        destroy: desc
            .destroy
            .ok_or_else(|| "Native DSP descriptor missing 'destroy' fn".to_string())?,
        reset: desc
            .reset
            .ok_or_else(|| "Native DSP descriptor missing 'reset' fn".to_string())?,
        set_param: desc
            .set_param
            .ok_or_else(|| "Native DSP descriptor missing 'set_param' fn".to_string())?,
        process_interleaved: desc
            .process_interleaved
            .ok_or_else(|| "Native DSP descriptor missing 'process_interleaved' fn".to_string())?,
    })
}

/// Streams a native DSP library file and returns lowercase SHA-256 hex.
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to hash '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Wraps an opaque `eclipse_dsp_v1` C-ABI DSP instance, destroying the instance before unloading.
pub struct CAbiDspProcessor {
    vtable: ValidatedDspV1,
    instance: *mut c_void,
    params: Arc<AtomicParamBank>,
    last_params: [f32; MAX_DSP_PARAMS],
    _library: Option<libloading::Library>,
}

// SAFETY: Opaque plugin instance is owned exclusively by this wrapper and moved once onto the
// single audio processing thread (`SafeDspSlot` under exclusive `&mut` lock access).
unsafe impl Send for CAbiDspProcessor {}

impl CAbiDspProcessor {
    pub fn load_from_library(
        path: &Path,
        expected_sha256: &str,
        sample_rate: u32,
        channels: u16,
        params: Arc<AtomicParamBank>,
    ) -> Result<Self, String> {
        let actual_sha = compute_file_sha256(path)?;
        if !actual_sha.eq_ignore_ascii_case(expected_sha256.trim()) {
            return Err(format!(
                "Native DSP SHA-256 mismatch for '{}' (expected {}, found {}); refusing to load",
                path.display(),
                expected_sha256.trim(),
                actual_sha
            ));
        }

        // SAFETY: Caller explicitly verified user trust and file SHA-256 immediately before loading.
        let lib = unsafe { libloading::Library::new(path) }
            .map_err(|e| format!("Failed to load native DSP library '{}': {e}", path.display()))?;

        // SAFETY: Symbol signature matches `const EclipseDspV1Descriptor* eclipse_dsp_v1_descriptor(void)`.
        let sym: libloading::Symbol<'_, unsafe extern "C" fn() -> *const EclipseDspV1Descriptor> =
            unsafe { lib.get(ECLIPSE_DSP_DESCRIPTOR_SYMBOL) }.map_err(|e| {
                format!(
                    "Native DSP library '{}' missing 'eclipse_dsp_v1_descriptor': {e}",
                    path.display()
                )
            })?;

        // SAFETY: Entrypoint takes no args and returns either null or a static descriptor pointer.
        let desc_ptr = unsafe { sym() };
        if desc_ptr.is_null() {
            return Err("Native DSP descriptor pointer is null".to_string());
        }
        // SAFETY: Checked non-null; `EclipseDspV1Descriptor` is `#[repr(C)] + Copy`.
        let desc = unsafe { *desc_ptr };
        Self::from_descriptor_with_lib(&desc, sample_rate, channels, params, Some(lib))
    }

    pub fn from_descriptor(
        desc: &EclipseDspV1Descriptor,
        sample_rate: u32,
        channels: u16,
        params: Arc<AtomicParamBank>,
    ) -> Result<Self, String> {
        Self::from_descriptor_with_lib(desc, sample_rate, channels, params, None)
    }

    fn from_descriptor_with_lib(
        desc: &EclipseDspV1Descriptor,
        sample_rate: u32,
        channels: u16,
        params: Arc<AtomicParamBank>,
        library: Option<libloading::Library>,
    ) -> Result<Self, String> {
        let vtable = validate_descriptor(desc)?;
        let sr = sample_rate.max(8_000);
        // SAFETY: `vtable.create` was validated non-null and follows `eclipse_dsp_v1` C ABI.
        let instance = unsafe { (vtable.create)(sr, channels) };
        if instance.is_null() {
            return Err("Native DSP create() returned null instance".to_string());
        }

        let mut last_params = [0.0f32; MAX_DSP_PARAMS];
        for (idx, cached) in last_params.iter_mut().enumerate().take(vtable.param_count) {
            let val = params.get(idx);
            *cached = val;
            // SAFETY: `instance` is valid & non-null and `idx < param_count`.
            unsafe { (vtable.set_param)(instance, idx as u32, val) };
        }

        Ok(Self {
            vtable,
            instance,
            params,
            last_params,
            _library: library,
        })
    }
}

impl DspProcessor for CAbiDspProcessor {
    fn reset(&mut self, sample_rate: u32, channels: u16) {
        if self.instance.is_null() {
            return;
        }
        // SAFETY: `self.instance` was created by `vtable.create` and not yet destroyed.
        unsafe { (self.vtable.reset)(self.instance, sample_rate.max(8_000), channels) };
    }

    fn process_interleaved(&mut self, samples: &mut [f32], frames: usize, channels: u16) {
        let ch = channels as usize;
        if self.instance.is_null() || ch == 0 || frames == 0 || samples.len() < frames * ch {
            return;
        }
        for idx in 0..self.vtable.param_count {
            let val = self.params.get(idx);
            if val.to_bits() != self.last_params[idx].to_bits() {
                self.last_params[idx] = val;
                // SAFETY: `self.instance` is valid and `idx < param_count`.
                unsafe { (self.vtable.set_param)(self.instance, idx as u32, val) };
            }
        }
        // SAFETY: `samples` contains at least `frames * channels` valid initialized `f32` elements.
        unsafe {
            (self.vtable.process_interleaved)(
                self.instance,
                samples.as_mut_ptr(),
                frames as u32,
                channels,
            );
        }
    }
}

impl Drop for CAbiDspProcessor {
    fn drop(&mut self) {
        if !self.instance.is_null() {
            // SAFETY: Destroy opaque C instance strictly BEFORE `_library` field is dropped.
            unsafe { (self.vtable.destroy)(self.instance) };
            self.instance = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct MockCState {
        gain: f32,
        resets: usize,
    }

    static DESTROYED_FLAG: AtomicBool = AtomicBool::new(false);
    static PROCESS_COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn mock_create(_sr: u32, _ch: u16) -> *mut c_void {
        DESTROYED_FLAG.store(false, Ordering::SeqCst);
        PROCESS_COUNT.store(0, Ordering::SeqCst);
        let boxed = Box::new(MockCState {
            gain: 1.0,
            resets: 0,
        });
        Box::into_raw(boxed).cast()
    }

    unsafe extern "C" fn mock_destroy(inst: *mut c_void) {
        if !inst.is_null() {
            // SAFETY: Allocated via `Box::into_raw` in `mock_create`.
            let _ = unsafe { Box::from_raw(inst.cast::<MockCState>()) };
            DESTROYED_FLAG.store(true, Ordering::SeqCst);
        }
    }

    unsafe extern "C" fn mock_reset(inst: *mut c_void, _sr: u32, _ch: u16) {
        if !inst.is_null() {
            // SAFETY: Valid pointer from `mock_create`.
            let st = unsafe { &mut *inst.cast::<MockCState>() };
            st.resets += 1;
        }
    }

    unsafe extern "C" fn mock_set_param(inst: *mut c_void, idx: u32, val: f32) {
        if !inst.is_null() && idx == 0 {
            // SAFETY: Valid pointer from `mock_create`.
            let st = unsafe { &mut *inst.cast::<MockCState>() };
            st.gain = val;
        }
    }

    unsafe extern "C" fn mock_process(inst: *mut c_void, samples: *mut f32, frames: u32, ch: u16) {
        if inst.is_null() || samples.is_null() {
            return;
        }
        let total = frames as usize * ch as usize;
        // SAFETY: `mock_process` is only called with a valid slice of `frames * ch` elements.
        let slice = unsafe { std::slice::from_raw_parts_mut(samples, total) };
        let st = unsafe { &mut *inst.cast::<MockCState>() };
        for s in slice {
            *s *= st.gain;
        }
        PROCESS_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn test_validate_descriptor_rejects_bad_version_and_null_pointers() {
        let valid = EclipseDspV1Descriptor {
            abi_version: ECLIPSE_DSP_ABI_VERSION,
            param_count: 1,
            create: Some(mock_create),
            destroy: Some(mock_destroy),
            reset: Some(mock_reset),
            set_param: Some(mock_set_param),
            process_interleaved: Some(mock_process),
        };
        assert!(validate_descriptor(&valid).is_ok());

        let mut bad_ver = valid;
        bad_ver.abi_version = 99;
        assert!(validate_descriptor(&bad_ver).is_err());

        let mut null_fn = valid;
        null_fn.process_interleaved = None;
        assert!(validate_descriptor(&null_fn).is_err());
    }

    #[test]
    fn test_cabi_processor_lifecycle_and_sha256_mismatch() {
        let valid = EclipseDspV1Descriptor {
            abi_version: ECLIPSE_DSP_ABI_VERSION,
            param_count: 1,
            create: Some(mock_create),
            destroy: Some(mock_destroy),
            reset: Some(mock_reset),
            set_param: Some(mock_set_param),
            process_interleaved: Some(mock_process),
        };

        let params = Arc::new(AtomicParamBank::new());
        params.set(0, 0.5);

        {
            let mut proc = CAbiDspProcessor::from_descriptor(&valid, 48_000, 2, Arc::clone(&params))
                .expect("create mock C-ABI processor");
            proc.reset(96_000, 2);
            let mut buf = [0.8f32; 8];
            proc.process_interleaved(&mut buf, 4, 2);
            assert!((buf[0] - 0.4).abs() < 1e-6);

            params.set(0, 0.25);
            proc.process_interleaved(&mut buf, 4, 2);
            assert!((buf[0] - 0.1).abs() < 1e-6);
            assert_eq!(PROCESS_COUNT.load(Ordering::SeqCst), 2);
        }
        assert!(DESTROYED_FLAG.load(Ordering::SeqCst));

        // Refuse mismatched SHA-256 without loading DLL
        let dir = tempfile::TempDir::new().unwrap();
        let fake_dll = dir.path().join("fake.dll");
        std::fs::write(&fake_dll, b"not-a-real-dll").unwrap();
        let err = CAbiDspProcessor::load_from_library(
            &fake_dll,
            "0000000000000000000000000000000000000000000000000000000000000000",
            48_000,
            2,
            params,
        )
        .err()
        .expect("must refuse SHA mismatch");
        assert!(err.contains("SHA-256 mismatch"));
    }
}
