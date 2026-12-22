use std::env;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const PAYLOAD_MAGIC_LZMS: &[u8; 8] = b"AMLZMS02";
#[cfg(windows)]
const COMPRESS_ALGORITHM_LZMS: u32 = 5;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
}

#[cfg(windows)]
fn compress_lzms_windows(raw: &[u8]) -> Option<Vec<u8>> {
    type CreateCompressorFn =
        unsafe extern "system" fn(u32, *const c_void, *mut *mut c_void) -> i32;
    type CompressFn = unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        usize,
        *mut c_void,
        usize,
        *mut usize,
    ) -> i32;
    type CloseCompressorFn = unsafe extern "system" fn(*mut c_void) -> i32;
    type CreateDecompressorFn =
        unsafe extern "system" fn(u32, *const c_void, *mut *mut c_void) -> i32;
    type DecompressFn = unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        usize,
        *mut c_void,
        usize,
        *mut usize,
    ) -> i32;
    type CloseDecompressorFn = unsafe extern "system" fn(*mut c_void) -> i32;

    if raw.len() < 1024 {
        return None;
    }
    unsafe {
        let hmod = LoadLibraryA(b"Cabinet.dll\0".as_ptr());
        if hmod.is_null() {
            return None;
        }
        let p_create = GetProcAddress(hmod, b"CreateCompressor\0".as_ptr());
        let p_compress = GetProcAddress(hmod, b"Compress\0".as_ptr());
        let p_close = GetProcAddress(hmod, b"CloseCompressor\0".as_ptr());
        let p_dcreate = GetProcAddress(hmod, b"CreateDecompressor\0".as_ptr());
        let p_decomp = GetProcAddress(hmod, b"Decompress\0".as_ptr());
        let p_dclose = GetProcAddress(hmod, b"CloseDecompressor\0".as_ptr());
        if p_create.is_null()
            || p_compress.is_null()
            || p_close.is_null()
            || p_dcreate.is_null()
            || p_decomp.is_null()
            || p_dclose.is_null()
        {
            return None;
        }
        let create_compressor: CreateCompressorFn = std::mem::transmute(p_create);
        let compress: CompressFn = std::mem::transmute(p_compress);
        let close_compressor: CloseCompressorFn = std::mem::transmute(p_close);
        let create_decompressor: CreateDecompressorFn = std::mem::transmute(p_dcreate);
        let decompress: DecompressFn = std::mem::transmute(p_decomp);
        let close_decompressor: CloseDecompressorFn = std::mem::transmute(p_dclose);

        let mut h_comp: *mut c_void = std::ptr::null_mut();
        if create_compressor(COMPRESS_ALGORITHM_LZMS, std::ptr::null(), &mut h_comp) == 0
            || h_comp.is_null()
        {
            return None;
        }
        let mut comp_size: usize = 0;
        let _ = compress(
            h_comp,
            raw.as_ptr() as *const c_void,
            raw.len(),
            std::ptr::null_mut(),
            0,
            &mut comp_size,
        );
        if comp_size == 0 {
            let _ = close_compressor(h_comp);
            return None;
        }
        let mut compressed = vec![0u8; comp_size];
        let mut written: usize = 0;
        let ok = compress(
            h_comp,
            raw.as_ptr() as *const c_void,
            raw.len(),
            compressed.as_mut_ptr() as *mut c_void,
            compressed.len(),
            &mut written,
        );
        let _ = close_compressor(h_comp);
        if ok == 0 || written == 0 || written >= raw.len() {
            return None;
        }
        compressed.truncate(written);

        // Verify exact bit-for-bit decompression parity before embedding in installer!
        let mut h_dec: *mut c_void = std::ptr::null_mut();
        if create_decompressor(COMPRESS_ALGORITHM_LZMS, std::ptr::null(), &mut h_dec) == 0
            || h_dec.is_null()
        {
            return None;
        }
        let mut verify_buf = vec![0u8; raw.len()];
        let mut verify_len: usize = 0;
        let dec_ok = decompress(
            h_dec,
            compressed.as_ptr() as *const c_void,
            compressed.len(),
            verify_buf.as_mut_ptr() as *mut c_void,
            verify_buf.len(),
            &mut verify_len,
        );
        let _ = close_decompressor(h_dec);
        assert!(
            dec_ok != 0 && verify_len == raw.len() && verify_buf == raw,
            "LZMS build-time payload verification failed"
        );

        let checksum = fnv1a_64(raw);
        let mut framed = Vec::with_capacity(24 + compressed.len());
        framed.extend_from_slice(PAYLOAD_MAGIC_LZMS);
        framed.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        framed.extend_from_slice(&checksum.to_le_bytes());
        framed.extend_from_slice(&compressed);
        Some(framed)
    }
}

fn encode_payload(raw: &[u8]) -> Vec<u8> {
    #[cfg(windows)]
    if let Some(lzms) = compress_lzms_windows(raw) {
        return lzms;
    }
    raw.to_vec()
}

fn main() {
    println!("cargo:rerun-if-changed=installer.manifest");
    println!("cargo:rerun-if-changed=installer.rc");
    println!("cargo:rerun-if-changed=../icons/icon.ico");
    println!("cargo:rerun-if-changed=../c_proxy/amp_proxy.dll");
    println!("cargo:rerun-if-env-changed=AM_LIGHT_BIN_PATH");
    println!("cargo:rerun-if-env-changed=AM_LIGHT_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=AM_LIGHT_BUILD_TIME");
    let build_channel = env::var("AM_LIGHT_BUILD_CHANNEL").unwrap_or_default();
    let build_time = env::var("AM_LIGHT_BUILD_TIME").unwrap_or_default();
    println!("cargo:rustc-env=AM_LIGHT_BUILD_CHANNEL={}", build_channel.trim());
    println!("cargo:rustc-env=AM_LIGHT_BUILD_TIME={}", build_time.trim());

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // Resolve built AM-Light.exe payload without requiring the binary to be tracked in git
    let payload_src = env::var_os("AM_LIGHT_BIN_PATH")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            let parent_exe = manifest_dir.join("..").join("AM-Light.exe");
            parent_exe.is_file().then_some(parent_exe)
        });

    let payload_dst = out_dir.join("payload_am_light.exe.lzms");
    if let Some(src) = payload_src {
        println!("cargo:rerun-if-changed={}", src.display());
        let raw = fs::read(&src).expect("read AM-Light.exe payload");
        let encoded = encode_payload(&raw);
        fs::write(&payload_dst, &encoded).expect("write compressed AM-Light.exe payload");
    } else {
        fs::write(&payload_dst, b"PLACEHOLDER").expect("write placeholder payload");
    }

    let dll_src = manifest_dir.join("..").join("c_proxy").join("amp_proxy.dll");
    let dll_dst = out_dir.join("payload_amp_proxy.dll.lzms");
    let dll_raw = fs::read(&dll_src).expect("read amp_proxy.dll payload");
    let dll_encoded = encode_payload(&dll_raw);
    fs::write(&dll_dst, &dll_encoded).expect("write compressed amp_proxy.dll payload");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let res_obj = out_dir.join("am_light_setup_res.o");
        let rc_path = manifest_dir.join("installer.rc");
        let status = Command::new("windres")
            .current_dir(&manifest_dir)
            .arg("--input")
            .arg(&rc_path)
            .arg("--output")
            .arg(&res_obj)
            .arg("--output-format=coff")
            .status()
            .expect("failed to invoke windres.exe");
        assert!(status.success(), "windres failed on installer.rc");
        println!("cargo:rustc-link-arg={}", res_obj.display());
    }
}
