#![cfg(target_os = "windows")]

//! Shared runtime HLSL -> DXBC compiler and two-tier (RAM + disk) content-hashed cache.
//!
//! Loads `d3dcompiler_47.dll` (with fallback to `_46` / `_43`) once per process via `OnceCell`
//! and caches compiled DXBC bytecode in memory and under `%LOCALAPPDATA%\AM-Light\shader_cache`
//! so GPU visualizers (`VizShadersGpu`, `AudioLinkGpu`) avoid multi-second UI stalls on open.

use once_cell::sync::{Lazy, OnceCell};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{c_void, OsStr};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use windows::core::{Interface, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::GetCurrentThreadId;

/// `D3DCOMPILE_OPTIMIZATION_LEVEL1` (`0`): compiles loop-heavy raymarch and triangle HLSL
/// significantly faster than `LEVEL3` (`1 << 15`) with negligible runtime GPU difference.
pub const SHADER_OPT_FLAGS: u32 = 0;

/// Single shader prewarm descriptor: `(cache_key, hlsl_source, source_name_nul, target_nul)`.
pub type PrewarmShaderJob = (&'static str, String, &'static [u8], &'static [u8]);

const CACHE_FORMAT_TAG: &[u8] = b"AM_DXBC_V1";
const DXBC_MAGIC: &[u8; 4] = b"DXBC";
const DXBC_MIN_BYTES: usize = 32;
const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME: u64 = 0x0000_0100_0000_01b3;

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const c_void,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const c_void,
    p_include: *const c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut *mut c_void,
    pp_error_msgs: *mut *mut c_void,
) -> HRESULT;

struct D3DCompiler {
    /// Kept alive so the loaded `d3dcompiler_*.dll` module remains mapped for process lifetime.
    _module_addr: usize,
    compile_fn: D3DCompileFn,
}

static D3D_COMPILER: OnceCell<Option<D3DCompiler>> = OnceCell::new();
static RAM_CACHE: Lazy<Mutex<HashMap<u64, Vec<u8>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);
static PREWARM_STARTED: AtomicBool = AtomicBool::new(false);

fn load_d3d_compiler() -> Option<D3DCompiler> {
    const CANDIDATES: &[&[u16]] = &[
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'7' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'6' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'3' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
    ];
    unsafe {
        for &wide in CANDIDATES {
            if let Ok(hmod) = LoadLibraryW(PCWSTR(wide.as_ptr())) {
                if let Some(proc_ptr) = GetProcAddress(hmod, PCSTR(b"D3DCompile\0".as_ptr())) {
                    let compile_fn: D3DCompileFn = std::mem::transmute(proc_ptr);
                    return Some(D3DCompiler {
                        _module_addr: hmod.0 as usize,
                        compile_fn,
                    });
                }
                let _ = FreeLibrary(hmod);
            }
        }
    }
    None
}

#[inline]
fn cached_compile_fn() -> Result<D3DCompileFn, String> {
    D3D_COMPILER
        .get_or_init(load_d3d_compiler)
        .as_ref()
        .map(|compiler| compiler.compile_fn)
        .ok_or_else(|| "d3dcompiler_47.dll unavailable".to_string())
}

#[inline]
fn ensure_nul_terminated<'a>(bytes: &'a [u8], fallback: &'static [u8]) -> Cow<'a, [u8]> {
    if bytes.is_empty() {
        return Cow::Borrowed(fallback);
    }
    if bytes.last() == Some(&0) {
        Cow::Borrowed(bytes)
    } else {
        let mut owned = Vec::with_capacity(bytes.len() + 1);
        owned.extend_from_slice(bytes);
        owned.push(0);
        Cow::Owned(owned)
    }
}

#[inline]
fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
}

fn compute_shader_hash(cache_key: &str, target_nul: &[u8], source: &str) -> u64 {
    let mut hash = FNV1A_64_OFFSET_BASIS;
    fnv1a_update(&mut hash, CACHE_FORMAT_TAG);
    fnv1a_update(&mut hash, &[0xff]);
    fnv1a_update(&mut hash, cache_key.as_bytes());
    fnv1a_update(&mut hash, &[0xff]);
    fnv1a_update(&mut hash, target_nul);
    fnv1a_update(&mut hash, &[0xff]);
    fnv1a_update(&mut hash, &SHADER_OPT_FLAGS.to_le_bytes());
    fnv1a_update(&mut hash, &[0xff]);
    fnv1a_update(&mut hash, source.as_bytes());
    hash
}

#[inline]
fn is_valid_dxbc(bytes: &[u8]) -> bool {
    if bytes.len() < DXBC_MIN_BYTES || &bytes[0..4] != DXBC_MAGIC {
        return false;
    }
    let declared_len = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;
    declared_len == bytes.len()
}

fn sanitize_cache_key(cache_key: &str) -> String {
    let mut out = String::with_capacity(cache_key.len().min(64));
    for ch in cache_key.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "shader".to_string()
    } else {
        trimmed.to_string()
    }
}

fn cache_file_name(cache_key: &str, hash: u64) -> String {
    let safe_key = sanitize_cache_key(cache_key);
    format!("{safe_key}_{hash:016x}.dxbc")
}

fn resolve_disk_cache_dir_from_env(
    override_dir: Option<&OsStr>,
    test_sandbox: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if test_sandbox.is_some() {
        return None;
    }
    local_appdata
        .filter(|v| !v.is_empty())
        .map(|base| PathBuf::from(base).join("AM-Light").join("shader_cache"))
}

fn resolve_disk_cache_dir() -> Option<PathBuf> {
    let override_dir = std::env::var_os("AM_LIGHT_SHADER_CACHE_DIR");
    let test_sandbox = std::env::var_os("AM_LIGHT_TEST_SANDBOX");
    let local_appdata = std::env::var_os("LOCALAPPDATA");
    resolve_disk_cache_dir_from_env(
        override_dir.as_deref(),
        test_sandbox.as_deref(),
        local_appdata.as_deref(),
    )
}

fn write_dxbc_atomic(dir: &Path, file_name: &str, bytecode: &[u8]) {
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let final_path = dir.join(file_name);
    let pid = std::process::id();
    let tid = unsafe { GetCurrentThreadId() };
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{file_name}.tmp.{pid}.{tid}.{seq}"));

    if fs::write(&tmp_path, bytecode).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return;
    }

    if fs::rename(&tmp_path, &final_path).is_ok() {
        return;
    }

    if let Ok(existing) = fs::read(&final_path) {
        if is_valid_dxbc(&existing) && existing == bytecode {
            let _ = fs::remove_file(&tmp_path);
            return;
        }
    }

    let _ = fs::remove_file(&final_path);
    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
}

/// Compiles `source` HLSL with `SHADER_OPT_FLAGS` via the process-cached `D3DCompile` function
/// pointer and returns `(dxbc_bytecode, compiler_warnings)`.
///
/// Always invokes `D3DCompile` directly without reading or writing the cache so zero-warning
/// shader tests observe real compiler diagnostics.
pub fn compile_hlsl_with_warnings(
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
) -> Result<(Vec<u8>, String), String> {
    if target_nul.is_empty() || target_nul[0] == 0 {
        return Err("empty HLSL target profile".to_string());
    }
    let compile_fn = cached_compile_fn()?;
    let safe_name = ensure_nul_terminated(name_nul, b"shader.hlsl\0");
    let safe_target = ensure_nul_terminated(target_nul, b"\0");

    unsafe {
        let mut code_raw: *mut c_void = std::ptr::null_mut();
        let mut err_raw: *mut c_void = std::ptr::null_mut();
        let hr = compile_fn(
            source.as_ptr() as *const c_void,
            source.len(),
            safe_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            b"main\0".as_ptr(),
            safe_target.as_ptr(),
            SHADER_OPT_FLAGS,
            0,
            &mut code_raw,
            &mut err_raw,
        );
        let err_msg = if !err_raw.is_null() {
            let err_blob = ID3DBlob::from_raw(err_raw);
            let ptr = err_blob.GetBufferPointer() as *const u8;
            let len = err_blob.GetBufferSize();
            if !ptr.is_null() && len > 0 {
                String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        if hr.is_err() || code_raw.is_null() {
            return Err(format!(
                "D3DCompile failed (hr={:#x}): {}",
                hr.0 as u32,
                err_msg.trim()
            ));
        }
        let code_blob = ID3DBlob::from_raw(code_raw);
        let ptr = code_blob.GetBufferPointer() as *const u8;
        let len = code_blob.GetBufferSize();
        if ptr.is_null() || len == 0 {
            return Err("D3DCompile returned empty bytecode".to_string());
        }
        let bytecode = std::slice::from_raw_parts(ptr, len).to_vec();
        if !is_valid_dxbc(&bytecode) {
            return Err("D3DCompile returned invalid DXBC bytecode".to_string());
        }
        Ok((bytecode, err_msg))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheOrigin {
    RamHit,
    DiskHit,
    Compiled,
}

fn get_or_compile_hlsl_with_dir(
    cache_key: &str,
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
    disk_dir: Option<&Path>,
) -> Result<(Vec<u8>, CacheOrigin), String> {
    let hash = compute_shader_hash(cache_key, target_nul, source);

    {
        let cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = cache.get(&hash) {
            return Ok((bytes.clone(), CacheOrigin::RamHit));
        }
    }

    let file_name = disk_dir.map(|_| cache_file_name(cache_key, hash));
    if let (Some(dir), Some(ref fname)) = (disk_dir, &file_name) {
        let path = dir.join(fname);
        if let Ok(bytes) = fs::read(&path) {
            if is_valid_dxbc(&bytes) {
                let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                cache.insert(hash, bytes.clone());
                return Ok((bytes, CacheOrigin::DiskHit));
            }
        }
    }

    let (bytecode, _warnings) = compile_hlsl_with_warnings(source, name_nul, target_nul)?;

    {
        let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(hash, bytecode.clone());
    }

    if let (Some(dir), Some(ref fname)) = (disk_dir, &file_name) {
        write_dxbc_atomic(dir, fname, &bytecode);
    }

    Ok((bytecode, CacheOrigin::Compiled))
}

/// Returns compiled DXBC bytecode for `source` using the two-tier content-hashed cache
/// (Tier 1 in-process RAM map, Tier 2 `%LOCALAPPDATA%\AM-Light\shader_cache` disk files).
pub fn get_or_compile_hlsl(
    cache_key: &str,
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
) -> Result<Vec<u8>, String> {
    let disk_dir = resolve_disk_cache_dir();
    get_or_compile_hlsl_with_dir(cache_key, source, name_nul, target_nul, disk_dir.as_deref())
        .map(|(bytecode, _)| bytecode)
}

#[inline]
fn should_skip_prewarm(jobs_empty: bool, test_sandbox_set: bool) -> bool {
    jobs_empty || test_sandbox_set
}

/// Spawns a one-shot background thread (`viz-shader-prewarm`) that populates both RAM and disk
/// DXBC caches for all `jobs` without blocking the UI thread.
///
/// Automatically skipped when `AM_LIGHT_TEST_SANDBOX` is set so unit tests remain deterministic.
pub fn spawn_background_prewarm(
    jobs: Vec<(&'static str, String, &'static [u8], &'static [u8])>,
) {
    if should_skip_prewarm(jobs.is_empty(), std::env::var_os("AM_LIGHT_TEST_SANDBOX").is_some()) {
        return;
    }
    if PREWARM_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let spawn_result = std::thread::Builder::new()
        .name("viz-shader-prewarm".to_string())
        .spawn(move || {
            let started = Instant::now();
            let total = jobs.len();
            let mut compiled_ok = 0usize;
            for (cache_key, source, name_nul, target_nul) in jobs {
                match get_or_compile_hlsl(cache_key, &source, name_nul, target_nul) {
                    Ok(_) => compiled_ok += 1,
                    Err(err) => {
                        crate::logger::warn(
                            "viz_shader_cache",
                            &format!("prewarm shader '{cache_key}' failed: {err}"),
                        );
                    }
                }
            }
            crate::logger::info(
                "viz_shader_cache",
                &format!(
                    "prewarm completed {compiled_ok}/{total} shaders in {:.1} ms",
                    started.elapsed().as_secs_f64() * 1000.0
                ),
            );
        });
    if spawn_result.is_err() {
        PREWARM_STARTED.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::time::Duration;

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "{prefix}_{}_{}_{}",
                std::process::id(),
                unsafe { GetCurrentThreadId() },
                seq
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp shader cache dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    const SAMPLE_PS_HLSL: &str = r#"
cbuffer TestParams : register(b0) {
    float4 u_time_res;
    float4 u_color;
};

struct PSInput {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

float4 main(PSInput input) : SV_TARGET {
    float2 p = input.uv * 2.0 - 1.0;
    float acc = 0.0;
    [loop]
    for (int i = 0; i < 8; i++) {
        float fi = (float)i + 1.0;
        p = float2(
            p.x * cos(0.37 * fi) - p.y * sin(0.37 * fi),
            p.x * sin(0.37 * fi) + p.y * cos(0.37 * fi)
        );
        acc += sin(p.x * fi + u_time_res.x) * cos(p.y * fi - u_time_res.x) / fi;
    }
    float3 rgb = saturate(u_color.rgb * (0.5 + 0.5 * acc));
    return float4(rgb, 1.0);
}
"#;

    #[test]
    fn dxbc_cache_compiles_validates_magic_and_hits_ram_and_disk() {
        let tmp = TempDirGuard::new("am_light_dxbc_cache_test");
        let cache_key = "test_ps_cache_roundtrip";
        let name_nul = b"test_ps_cache_roundtrip.hlsl\0";
        let target_nul = b"ps_4_0\0";
        let hash = compute_shader_hash(cache_key, target_nul, SAMPLE_PS_HLSL);
        let expected_file = tmp.path.join(cache_file_name(cache_key, hash));

        // Ensure clean RAM slot before measuring cold compile.
        {
            let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.remove(&hash);
        }

        // 1. Cold compile populates both RAM and disk with valid DXBC bytes.
        let t_cold = Instant::now();
        let (bc_cold, origin_cold) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("cold HLSL compile must succeed");
        let cold_elapsed = t_cold.elapsed();
        assert_eq!(origin_cold, CacheOrigin::Compiled);
        assert!(
            bc_cold.len() >= DXBC_MIN_BYTES,
            "DXBC bytecode unexpectedly small: {} bytes",
            bc_cold.len()
        );
        assert_eq!(&bc_cold[0..4], b"DXBC", "compiled output must start with DXBC magic");
        assert!(expected_file.is_file(), "disk cache file must exist after cold compile");
        assert_eq!(
            fs::read(&expected_file).expect("read cached dxbc file"),
            bc_cold,
            "disk file bytes must match cold compiled bytecode"
        );

        // No stray temporary atomic-write files left behind.
        let tmp_leftovers: Vec<_> = fs::read_dir(&tmp.path)
            .expect("list temp dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            tmp_leftovers.is_empty(),
            "atomic write left temporary files: {tmp_leftovers:?}"
        );

        // 2. Second call hits Tier 1 RAM cache in < 1 ms and returns bit-identical bytes.
        let t_ram = Instant::now();
        let (bc_ram, origin_ram) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("RAM cache hit must succeed");
        let ram_elapsed = t_ram.elapsed();
        assert_eq!(origin_ram, CacheOrigin::RamHit);
        assert_eq!(bc_ram, bc_cold);
        assert!(
            ram_elapsed < Duration::from_millis(1),
            "RAM hit took {:?}, expected < 1 ms",
            ram_elapsed
        );

        // 3. Evict RAM entry and verify Tier 2 disk hit returns bit-identical bytes.
        {
            let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.remove(&hash);
        }
        let t_disk = Instant::now();
        let (bc_disk, origin_disk) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("disk cache hit must succeed");
        let disk_elapsed = t_disk.elapsed();
        assert_eq!(origin_disk, CacheOrigin::DiskHit);
        assert_eq!(bc_disk, bc_cold);

        // Confirm disk hit repopulated Tier 1 RAM cache.
        let (bc_after_disk, origin_after_disk) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("RAM hit after disk load must succeed");
        assert_eq!(origin_after_disk, CacheOrigin::RamHit);
        assert_eq!(bc_after_disk, bc_cold);

        // 4. Corrupt the disk cache file (bad magic) and evict RAM: must ignore & recompile.
        let mut corrupt_bytes = vec![0xA5u8; 96];
        corrupt_bytes[0..4].copy_from_slice(b"BAD!");
        fs::write(&expected_file, &corrupt_bytes).expect("write corrupt cache file");
        {
            let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.remove(&hash);
        }
        let (bc_repaired, origin_repaired) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("corrupt disk cache must trigger clean recompile");
        assert_eq!(origin_repaired, CacheOrigin::Compiled);
        assert_eq!(bc_repaired, bc_cold);
        assert_eq!(
            fs::read(&expected_file).expect("read repaired disk cache file"),
            bc_cold,
            "repaired disk cache file must overwrite corrupt bytes"
        );

        // 5. Truncated DXBC file (< 32 bytes even with DXBC prefix) must also recompile cleanly.
        fs::write(&expected_file, &bc_cold[..16]).expect("write truncated cache file");
        {
            let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.remove(&hash);
        }
        let (bc_trunc_repaired, origin_trunc) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("truncated disk cache must trigger clean recompile");
        assert_eq!(origin_trunc, CacheOrigin::Compiled);
        assert_eq!(bc_trunc_repaired, bc_cold);

        // 6. Removing the disk file while RAM is warm still serves bit-identical bytes from RAM
        // without recreating the disk file.
        fs::remove_file(&expected_file).expect("remove disk cache file");
        let (bc_ram_only, origin_ram_only) = get_or_compile_hlsl_with_dir(
            cache_key,
            SAMPLE_PS_HLSL,
            name_nul,
            target_nul,
            Some(&tmp.path),
        )
        .expect("RAM hit must succeed without disk file");
        assert_eq!(origin_ram_only, CacheOrigin::RamHit);
        assert_eq!(bc_ram_only, bc_cold);
        assert!(
            !expected_file.exists(),
            "RAM hit must not touch disk or rewrite removed file"
        );

        // 7. Repeat 5 measured cycles (compiler DLL already resident) to report median + range.
        const RUNS: usize = 5;
        let mut cold_us = [0.0f64; RUNS];
        let mut ram_us = [0.0f64; RUNS];
        let mut disk_us = [0.0f64; RUNS];
        for i in 0..RUNS {
            let _ = fs::remove_file(&expected_file);
            {
                let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                cache.remove(&hash);
            }
            let t0 = Instant::now();
            let (bc_c, orig_c) = get_or_compile_hlsl_with_dir(
                cache_key,
                SAMPLE_PS_HLSL,
                name_nul,
                target_nul,
                Some(&tmp.path),
            )
            .expect("measured cold compile");
            cold_us[i] = t0.elapsed().as_secs_f64() * 1_000_000.0;
            assert_eq!(orig_c, CacheOrigin::Compiled);
            assert_eq!(bc_c, bc_cold);

            let t1 = Instant::now();
            let (bc_r, orig_r) = get_or_compile_hlsl_with_dir(
                cache_key,
                SAMPLE_PS_HLSL,
                name_nul,
                target_nul,
                Some(&tmp.path),
            )
            .expect("measured RAM hit");
            ram_us[i] = t1.elapsed().as_secs_f64() * 1_000_000.0;
            assert_eq!(orig_r, CacheOrigin::RamHit);
            assert_eq!(bc_r, bc_cold);

            {
                let mut cache = RAM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                cache.remove(&hash);
            }
            let t2 = Instant::now();
            let (bc_d, orig_d) = get_or_compile_hlsl_with_dir(
                cache_key,
                SAMPLE_PS_HLSL,
                name_nul,
                target_nul,
                Some(&tmp.path),
            )
            .expect("measured disk hit");
            disk_us[i] = t2.elapsed().as_secs_f64() * 1_000_000.0;
            assert_eq!(orig_d, CacheOrigin::DiskHit);
            assert_eq!(bc_d, bc_cold);
        }
        cold_us.sort_by(|a, b| a.total_cmp(b));
        ram_us.sort_by(|a, b| a.total_cmp(b));
        disk_us.sort_by(|a, b| a.total_cmp(b));

        println!(
            "[viz_shader_cache] bytes={}, initial_cold={:.3} ms, initial_ram={:.1} us, initial_disk={:.1} us | 5-run median (min..max): cold={:.3} ms ({:.3}..{:.3} ms), ram={:.1} us ({:.1}..{:.1} us), disk={:.1} us ({:.1}..{:.1} us)",
            bc_cold.len(),
            cold_elapsed.as_secs_f64() * 1000.0,
            ram_elapsed.as_secs_f64() * 1_000_000.0,
            disk_elapsed.as_secs_f64() * 1_000_000.0,
            cold_us[RUNS / 2] / 1000.0,
            cold_us[0] / 1000.0,
            cold_us[RUNS - 1] / 1000.0,
            ram_us[RUNS / 2],
            ram_us[0],
            ram_us[RUNS - 1],
            disk_us[RUNS / 2],
            disk_us[0],
            disk_us[RUNS - 1],
        );
    }

    #[test]
    fn compile_hlsl_with_warnings_succeeds_cleanly_and_surfaces_syntax_errors() {
        let (bytecode, warnings) = compile_hlsl_with_warnings(
            SAMPLE_PS_HLSL,
            b"sample_ps.hlsl\0",
            b"ps_4_0\0",
        )
        .expect("valid HLSL must compile");
        assert!(is_valid_dxbc(&bytecode));
        assert!(
            warnings.trim().is_empty(),
            "expected zero warnings, got: {warnings}"
        );

        // Non-NUL-terminated slices are safely NUL-terminated at the FFI boundary.
        let (bytecode_non_nul, warnings_non_nul) = compile_hlsl_with_warnings(
            SAMPLE_PS_HLSL,
            b"sample_ps.hlsl",
            b"ps_4_0",
        )
        .expect("non-NUL slices must compile cleanly");
        assert_eq!(bytecode_non_nul, bytecode);
        assert!(warnings_non_nul.trim().is_empty());

        let err = compile_hlsl_with_warnings(
            "float4 main() : SV_TARGET { return undefined_symbol; }",
            b"broken.hlsl\0",
            b"ps_4_0\0",
        )
        .expect_err("invalid HLSL must fail compilation");
        assert!(
            err.contains("D3DCompile failed"),
            "unexpected error format: {err}"
        );

        assert!(compile_hlsl_with_warnings(SAMPLE_PS_HLSL, b"a\0", b"").is_err());
    }

    #[test]
    fn prewarm_skip_and_filename_sanitization_behave_safely() {
        assert!(should_skip_prewarm(true, false));
        assert!(should_skip_prewarm(false, true));
        assert!(should_skip_prewarm(true, true));
        assert!(!should_skip_prewarm(false, false));

        assert_eq!(sanitize_cache_key("cloudy_silk"), "cloudy_silk");
        assert_eq!(sanitize_cache_key("viz/ps:1.hlsl"), "viz_ps_1_hlsl");
        assert_eq!(sanitize_cache_key("///..."), "shader");
    }

    #[test]
    fn resolve_disk_cache_dir_follows_env_precedence() {
        let custom = OsStr::new(r"E:\custom_cache");
        let sandbox = OsStr::new("1");
        let local_app = OsStr::new(r"C:\Users\demo\AppData\Local");

        assert_eq!(
            resolve_disk_cache_dir_from_env(Some(custom), Some(sandbox), Some(local_app)),
            Some(PathBuf::from(custom))
        );
        assert_eq!(
            resolve_disk_cache_dir_from_env(None, Some(sandbox), Some(local_app)),
            None
        );
        assert_eq!(
            resolve_disk_cache_dir_from_env(None, None, Some(local_app)),
            Some(
                PathBuf::from(local_app)
                    .join("AM-Light")
                    .join("shader_cache")
            )
        );
        assert_eq!(resolve_disk_cache_dir_from_env(None, None, None), None);
    }

    #[test]
    fn shader_hash_is_deterministic_and_distinct_across_inputs() {
        let h1 = compute_shader_hash("cloudy_silk", b"ps_4_0\0", SAMPLE_PS_HLSL);
        let h2 = compute_shader_hash("cloudy_silk", b"ps_4_0\0", SAMPLE_PS_HLSL);
        assert_eq!(h1, h2);

        let h_key = compute_shader_hash("cloudy_pool", b"ps_4_0\0", SAMPLE_PS_HLSL);
        let h_target = compute_shader_hash("cloudy_silk", b"vs_4_0\0", SAMPLE_PS_HLSL);
        let h_src = compute_shader_hash("cloudy_silk", b"ps_4_0\0", "float4 main() : SV_TARGET { return 0; }");
        assert_ne!(h1, h_key);
        assert_ne!(h1, h_target);
        assert_ne!(h1, h_src);

        // Field delimiter prevents concatenation ambiguity.
        assert_ne!(
            compute_shader_hash("ab", b"ps_4_0\0", "c"),
            compute_shader_hash("a", b"ps_4_0\0", "bc")
        );
    }
}
