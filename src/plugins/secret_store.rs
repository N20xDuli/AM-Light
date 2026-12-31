//! Per-plugin scoped Windows DPAPI secret storage and non-secret plugin config persistence.
//!
//! Each plugin's secrets are encrypted with `CryptProtectData` (`CRYPTPROTECT_UI_FORBIDDEN`)
//! bound to per-plugin entropy (`"AMLight.PluginSecret.v1:<plugin_id>"`), so ciphertext created
//! for one plugin cannot be decrypted under another plugin's ID. Plaintext and entropy buffers
//! are scrubbed via volatile writes + compiler fence before release.

use crate::plugins::PluginId;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{compiler_fence, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const ENTROPY_PREFIX: &str = "AMLight.PluginSecret.v1:";
const VAULT_SCHEMA_VERSION: u32 = 1;
const MAX_STATE_FILE_BYTES: usize = 4 * 1024 * 1024;
static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);
/// Serializes every read-modify-write of a vault file: the plugin center (UI thread) and
/// `am.secrets` (QuickJS worker) both edit the same file.
static VAULT_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Overwrites every byte of `buf` with zero using volatile writes and a `SeqCst` compiler fence
/// so the compiler cannot elide scrubbing before the buffer is dropped or freed.
pub(crate) fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned, uniquely borrowed mutable byte.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

struct ZeroizingVec(Vec<u8>);

impl ZeroizingVec {
    fn from_slice(data: &[u8]) -> Self {
        Self(data.to_vec())
    }

    fn from_vec(data: Vec<u8>) -> Self {
        Self(data)
    }

    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

impl Drop for ZeroizingVec {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.0);
    }
}

/// Guards against accidentally mutating real `%APPDATA%\AMLight` / `%LOCALAPPDATA%\AMLight`
/// directories when running inside a test harness or `AM_LIGHT_TEST_SANDBOX=1`.
pub(crate) fn ensure_not_prod_appdata_in_sandbox(path: &Path) -> Result<(), String> {
    if !crate::paths::is_test_sandbox() {
        return Ok(());
    }
    let lower = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let is_prod_appdata = (lower.contains("\\appdata\\roaming\\amlight\\")
        || lower.contains("\\appdata\\local\\amlight\\"))
        && !lower.contains("\\temp\\")
        && !lower.contains("\\amlight_paths_sandbox_")
        && !lower.contains("\\amlight_test_sandbox\\");
    if is_prod_appdata {
        return Err(format!(
            "refusing to touch production AppData path inside test sandbox: {}",
            path.display()
        ));
    }
    Ok(())
}

fn unique_tmp_path(target: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".to_string());
    let tmp_name = format!("{file_name}.{}.{nanos}.{seq}.tmp", std::process::id());
    match target.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    }
}

/// Files of ours that exist but could not be read, so what they hold is not in memory.
static UNREAD_FILES: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Remembers whether a file could be read, for [`set_unread_aside`].
pub(crate) fn note_read<T>(path: &Path, res: &std::io::Result<T>) {
    let mut unread = UNREAD_FILES.lock().unwrap_or_else(|e| e.into_inner());
    match res {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound && path.is_file() => {
            crate::logger::warn("Storage", &format!("could not read {}: {e}", path.display()));
            unread.insert(path.to_path_buf());
        }
        _ => {
            unread.remove(path);
        }
    }
}

/// Moves a file that was never read out of the way of a write, as `<name>.unread`. Where that
/// fails the write must not go on, or it would replace what the file holds with less.
pub(crate) fn set_unread_aside(path: &Path) -> Result<(), String> {
    let mut unread = UNREAD_FILES.lock().unwrap_or_else(|e| e.into_inner());
    if !unread.contains(path) {
        return Ok(());
    }
    let mut kept = path.as_os_str().to_owned();
    kept.push(".unread");
    match std::fs::rename(path, &kept) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{} could not be read and is not replaced: {e}", path.display()))
        }
        _ => {
            unread.remove(path);
            Ok(())
        }
    }
}

/// Atomically writes `data` to `path` via a unique same-directory `.tmp` file (`create_new`)
/// followed by `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` on Windows (`rename` elsewhere).
pub(crate) fn atomic_write_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    ensure_not_prod_appdata_in_sandbox(path)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    }
    set_unread_aside(path)?;

    let tmp = unique_tmp_path(path);
    let write_res = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("failed to create temp file {}: {e}", tmp.display()))?;
        file.write_all(data)
            .map_err(|e| format!("failed to write temp file {}: {e}", tmp.display()))?;
        let _ = file.sync_all();
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    let mut replaced = replace_file_atomic(&tmp, path);
    // Another program may hold the old file for a moment.
    for _ in 0..4 {
        if replaced.is_ok() || !path.is_file() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        replaced = replace_file_atomic(&tmp, path);
    }
    if let Err(err) = replaced {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn replace_file_atomic(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: Both `src_w` and `dst_w` are valid NUL-terminated UTF-16 paths alive for the call.
    let res = unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if res.is_ok() {
        return Ok(());
    }
    // Retry without WRITE_THROUGH for filesystems/drivers that reject it, keeping atomic replace.
    // SAFETY: Same live NUL-terminated UTF-16 buffers.
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING,
        )
    }
    .map_err(|e| {
        format!(
            "failed to replace {} atomically with {}: {e}",
            dst.display(),
            src.display()
        )
    })
}

#[cfg(not(target_os = "windows"))]
fn replace_file_atomic(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::rename(src, dst).map_err(|e| {
        format!(
            "failed to replace {} atomically with {}: {e}",
            dst.display(),
            src.display()
        )
    })
}

/// Reads a JSON file that is about to be changed and written back; a missing one is empty.
///
/// One that cannot be read (e.g. locked by a scanner) is an error, or the next write would replace
/// it with next to nothing. One that cannot be parsed is set aside as `<name>.json.damaged`.
pub(crate) fn read_json_for_edit<T: Default + serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: usize,
) -> Result<T, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        _ => {}
    }
    let raw = read_bounded_file(path, max_bytes)?;
    match serde_json::from_slice(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw)) {
        Ok(value) => Ok(value),
        Err(e) => {
            crate::logger::warn("plugins", &format!("{} is damaged: {e}", path.display()));
            ensure_not_prod_appdata_in_sandbox(path)?;
            std::fs::rename(path, path.with_extension("json.damaged"))
                .map_err(|e| format!("failed to set {} aside: {e}", path.display()))?;
            Ok(T::default())
        }
    }
}

/// Opens a file for reading. A virus scanner or a backup may hold it for a moment; callers that
/// went on without its content would replace it with an empty one on their next save.
fn open_patiently(path: &Path) -> std::io::Result<std::fs::File> {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    let mut tries = 0;
    loop {
        match std::fs::File::open(path) {
            Err(e)
                if matches!(e.raw_os_error(), Some(SHARING_VIOLATION | LOCK_VIOLATION))
                    && tries < 8 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            res => {
                note_read(path, &res);
                return res;
            }
        }
    }
}

/// Reads a file of ours whose content a later [`atomic_write_bytes`] replaces.
pub(crate) fn read_own_file(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut raw = Vec::new();
    open_patiently(path)?.read_to_end(&mut raw)?;
    Ok(raw)
}

/// Reads a UTF-8 file with a strict byte ceiling, guarding against oversized files.
pub(crate) fn read_bounded_utf8_file(path: &Path, max_bytes: usize) -> Result<String, String> {
    String::from_utf8(read_bounded_file(path, max_bytes)?)
        .map_err(|e| format!("{} is not valid UTF-8: {e}", path.display()))
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file =
        open_patiently(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "{} exceeds maximum size of {max_bytes} bytes ({} bytes)",
            path.display(),
            meta.len()
        ));
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes).min(64 * 1024));
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if buf.len() > max_bytes {
        return Err(format!(
            "{} exceeds maximum size of {max_bytes} bytes",
            path.display()
        ));
    }
    Ok(buf)
}

#[cfg(target_os = "windows")]
mod dpapi {
    use super::{zeroize_bytes, ZeroizingVec, ENTROPY_PREFIX};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    struct LocalBlobGuard {
        ptr: *mut u8,
        len: usize,
        zeroize_on_drop: bool,
    }

    impl Drop for LocalBlobGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was allocated by Windows DPAPI (`LocalAlloc`) with `self.len` bytes.
                unsafe {
                    if self.zeroize_on_drop && self.len > 0 {
                        zeroize_bytes(std::slice::from_raw_parts_mut(self.ptr, self.len));
                    }
                    let _ = LocalFree(Some(HLOCAL(self.ptr as *mut c_void)));
                }
            }
        }
    }

    fn build_entropy(plugin_id: &str) -> Result<ZeroizingVec, String> {
        let mut buf = Vec::with_capacity(ENTROPY_PREFIX.len() + plugin_id.len());
        buf.extend_from_slice(ENTROPY_PREFIX.as_bytes());
        buf.extend_from_slice(plugin_id.as_bytes());
        if buf.len() > u32::MAX as usize {
            zeroize_bytes(&mut buf);
            return Err("plugin_id entropy exceeds u32::MAX bytes".to_string());
        }
        Ok(ZeroizingVec::from_vec(buf))
    }

    pub fn protect(plugin_id: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        if plaintext.len() > u32::MAX as usize {
            return Err("secret plaintext exceeds u32::MAX bytes".to_string());
        }
        let mut input = ZeroizingVec::from_slice(plaintext);
        let mut entropy = build_entropy(plugin_id)?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: if input.len() == 0 {
                std::ptr::null_mut()
            } else {
                input.as_mut_ptr()
            },
        };
        let ent_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy.len() as u32,
            pbData: entropy.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `in_blob` and `ent_blob` point to valid buffers alive for the duration of the call;
        // `out_blob` is populated by DPAPI and released by `LocalBlobGuard`.
        unsafe {
            CryptProtectData(
                &in_blob,
                PCWSTR::null(),
                Some(&ent_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
            .map_err(|e| format!("DPAPI CryptProtectData failed: {e}"))?;
        }
        let guard = LocalBlobGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
            zeroize_on_drop: false,
        };
        if guard.ptr.is_null() || guard.len == 0 {
            return Err("DPAPI CryptProtectData returned empty buffer".to_string());
        }
        // SAFETY: `guard.ptr` points to `guard.len` initialized ciphertext bytes owned by `guard`.
        let sealed = unsafe { std::slice::from_raw_parts(guard.ptr, guard.len).to_vec() };
        Ok(sealed)
    }

    pub fn unprotect(plugin_id: &str, ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        if ciphertext.is_empty() {
            return Err("empty DPAPI ciphertext".to_string());
        }
        if ciphertext.len() > u32::MAX as usize {
            return Err("DPAPI ciphertext exceeds u32::MAX bytes".to_string());
        }
        let mut input = ciphertext.to_vec();
        let mut entropy = build_entropy(plugin_id)?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: input.as_mut_ptr(),
        };
        let ent_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy.len() as u32,
            pbData: entropy.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `in_blob` and `ent_blob` point to valid buffers alive for the call;
        // `out_blob` is zeroized and freed by `LocalBlobGuard`.
        unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                Some(&ent_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
            .map_err(|e| format!("DPAPI CryptUnprotectData failed: {e}"))?;
        }
        let guard = LocalBlobGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
            zeroize_on_drop: true,
        };
        let plain = if guard.ptr.is_null() || guard.len == 0 {
            Vec::new()
        } else {
            // SAFETY: `guard.ptr` points to `guard.len` initialized plaintext bytes owned by `guard`.
            unsafe { std::slice::from_raw_parts(guard.ptr, guard.len).to_vec() }
        };
        Ok(plain)
    }
}

#[cfg(not(target_os = "windows"))]
mod dpapi {
    pub fn protect(_plugin_id: &str, _plaintext: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI secret storage is only supported on Windows".to_string())
    }

    pub fn unprotect(_plugin_id: &str, _ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI secret storage is only supported on Windows".to_string())
    }
}

/// Encrypts a UTF-8 secret bound strictly to `plugin_id`'s entropy scope and encodes it as base64.
pub fn protect_secret_for_plugin(plugin_id: &str, plaintext: &str) -> Result<String, String> {
    if plugin_id.trim().is_empty() || plugin_id.contains('\0') {
        return Err("plugin_id must be a non-empty string without NUL bytes".to_string());
    }
    let cipher = dpapi::protect(plugin_id, plaintext.as_bytes())?;
    Ok(B64.encode(cipher))
}

/// Decrypts a base64 DPAPI blob strictly under `plugin_id`'s entropy scope.
pub fn unprotect_secret_for_plugin(plugin_id: &str, encoded: &str) -> Result<String, String> {
    if plugin_id.trim().is_empty() || plugin_id.contains('\0') {
        return Err("plugin_id must be a non-empty string without NUL bytes".to_string());
    }
    let raw = B64
        .decode(encoded.trim())
        .map_err(|e| format!("invalid base64 secret blob: {e}"))?;
    let plain = dpapi::unprotect(plugin_id, &raw)?;
    String::from_utf8(plain).map_err(|e| {
        let msg = format!("decrypted secret is not UTF-8: {e}");
        let mut bad = e.into_bytes();
        zeroize_bytes(&mut bad);
        msg
    })
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct EncryptedSecretVaultFile {
    schema_version: u32,
    /// `plugin_id -> (secret_key -> base64(DPAPI_BLOB))`
    entries: BTreeMap<String, BTreeMap<String, String>>,
}

/// File-backed per-plugin DPAPI secret vault (`secrets_dpapi.json`).
#[derive(Clone, Debug)]
pub struct SecretStore {
    path: PathBuf,
    vault: EncryptedSecretVaultFile,
}

impl SecretStore {
    pub fn default_path() -> PathBuf {
        crate::paths::plugin_secrets_path()
    }

    /// Loads an existing vault file for reading; one that is missing or corrupt counts as empty.
    pub fn load_from(path: PathBuf) -> Self {
        let vault = read_bounded_utf8_file(&path, MAX_STATE_FILE_BYTES)
            .ok()
            .and_then(|s| {
                serde_json::from_str::<EncryptedSecretVaultFile>(s.trim_start_matches('\u{feff}'))
                    .ok()
            })
            .unwrap_or_else(|| EncryptedSecretVaultFile {
                schema_version: VAULT_SCHEMA_VERSION,
                entries: BTreeMap::new(),
            });
        Self { path, vault }
    }

    /// Applies `edit` to the vault as it is on disk right now and saves it if it changed.
    /// Fails without writing when an existing vault cannot be read, and keeps a damaged one next to
    /// it (see [`read_json_for_edit`]).
    pub fn update<R>(
        path: &Path,
        edit: impl FnOnce(&mut Self) -> Result<R, String>,
    ) -> Result<R, String> {
        let _guard = VAULT_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = read_json_for_edit(path, MAX_STATE_FILE_BYTES)?;
        let mut store = Self { path: path.to_path_buf(), vault };
        let before = store.vault.clone();
        let out = edit(&mut store)?;
        if store.vault != before {
            store.save_atomic()?;
        }
        Ok(out)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_secret(
        &mut self,
        plugin_id: &str,
        key: &str,
        plaintext: &str,
    ) -> Result<(), String> {
        if plugin_id.trim().is_empty() || plugin_id.contains('\0') {
            return Err("plugin_id must be non-empty without NUL bytes".to_string());
        }
        if key.trim().is_empty() || key.contains('\0') {
            return Err("secret key must be non-empty without NUL bytes".to_string());
        }
        if plaintext.is_empty() {
            self.delete_secret(plugin_id, key);
            return Ok(());
        }
        let enc = protect_secret_for_plugin(plugin_id, plaintext)?;
        self.vault.schema_version = VAULT_SCHEMA_VERSION;
        self.vault
            .entries
            .entry(plugin_id.to_string())
            .or_default()
            .insert(key.to_string(), enc);
        Ok(())
    }

    pub fn get_secret(&self, plugin_id: &str, key: &str) -> Option<String> {
        let enc = self.vault.entries.get(plugin_id)?.get(key)?;
        unprotect_secret_for_plugin(plugin_id, enc).ok()
    }

    pub fn has_secret(&self, plugin_id: &str, key: &str) -> bool {
        self.vault
            .entries
            .get(plugin_id)
            .and_then(|m| m.get(key))
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn delete_secret(&mut self, plugin_id: &str, key: &str) -> bool {
        let Some(map) = self.vault.entries.get_mut(plugin_id) else {
            return false;
        };
        let removed = map.remove(key).is_some();
        if map.is_empty() {
            self.vault.entries.remove(plugin_id);
        }
        removed
    }

    pub fn delete_all_for_plugin(&mut self, plugin_id: &str) -> bool {
        self.vault.entries.remove(plugin_id).is_some()
    }

    pub fn all_secret_keys(&self, plugin_id: &str) -> Vec<String> {
        self.vault
            .entries
            .get(plugin_id)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn raw_ciphertext(&self, plugin_id: &str, key: &str) -> Option<&str> {
        self.vault
            .entries
            .get(plugin_id)
            .and_then(|m| m.get(key))
            .map(String::as_str)
    }

    pub fn save_atomic(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.vault)
            .map_err(|e| format!("failed to serialize secret vault: {e}"))?;
        atomic_write_bytes(&self.path, json.as_bytes())
    }
}

/// Per-plugin non-secret JSON configuration store (`plugin_configs/<plugin_id>.json`).
#[derive(Clone, Debug)]
pub struct PluginConfigStore {
    configs_dir: PathBuf,
}

impl PluginConfigStore {
    pub fn new(configs_dir: PathBuf) -> Self {
        Self { configs_dir }
    }

    pub fn default_store() -> Self {
        Self::new(crate::paths::plugin_configs_dir())
    }

    pub fn configs_dir(&self) -> &Path {
        &self.configs_dir
    }

    pub fn path_for(&self, plugin_id: &str) -> Result<PathBuf, String> {
        let id = PluginId::parse(plugin_id)?;
        Ok(self.configs_dir.join(format!("{}.json", id.as_str())))
    }

    pub fn read(
        &self,
        plugin_id: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let path = self.path_for(plugin_id)?;
        if !path.exists() {
            return Ok(serde_json::Map::new());
        }
        let Ok(raw) = read_bounded_utf8_file(&path, MAX_STATE_FILE_BYTES) else {
            return Ok(serde_json::Map::new());
        };
        Ok(
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
                raw.trim_start_matches('\u{feff}'),
            )
            .unwrap_or_default(),
        )
    }

    /// Changes one setting and keeps the others. Callers take turns.
    pub fn set(
        &self,
        plugin_id: &str,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), String> {
        let mut map: serde_json::Map<String, serde_json::Value> =
            read_json_for_edit(&self.path_for(plugin_id)?, MAX_STATE_FILE_BYTES)?;
        map.insert(key.to_string(), value);
        self.write(plugin_id, &map)
    }

    pub fn write(
        &self,
        plugin_id: &str,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), String> {
        let path = self.path_for(plugin_id)?;
        let json = serde_json::to_string_pretty(values)
            .map_err(|e| format!("failed to serialize plugin config: {e}"))?;
        atomic_write_bytes(&path, json.as_bytes())
    }

    /// Deletes the settings of a plugin and what it kept in `am.storage`.
    pub fn delete(&self, plugin_id: &str) -> Result<(), String> {
        let settings = self.path_for(plugin_id)?;
        let storage = settings.with_extension("storage.json");
        let damaged = [&settings, &storage].map(|p| p.with_extension("json.damaged"));
        for path in [settings, storage].into_iter().chain(damaged) {
            ensure_not_prod_appdata_in_sandbox(&path)?;
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(format!(
                        "failed to remove plugin config {}: {e}",
                        path.display()
                    ))
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::ScopedTestDataDir;

    #[test]
    fn secret_store_roundtrip_reload_and_delete() {
        let guard = ScopedTestDataDir::temp_unique("secret_store");
        let path = guard.root().join("secrets_dpapi.json");

        let mut store = SecretStore::load_from(path.clone());
        assert!(!store.has_secret("com.example.alpha", "api_key"));
        assert_eq!(store.get_secret("com.example.alpha", "api_key"), None);

        store
            .set_secret("com.example.alpha", "api_key", "sk-live-987654321")
            .expect("set secret");
        assert!(store.has_secret("com.example.alpha", "api_key"));
        assert_eq!(
            store.get_secret("com.example.alpha", "api_key").as_deref(),
            Some("sk-live-987654321")
        );
        store.save_atomic().expect("save atomic");

        let disk_raw = std::fs::read_to_string(&path).expect("read vault");
        assert!(
            !disk_raw.contains("sk-live-987654321"),
            "vault file must never store plaintext"
        );

        let mut reloaded = SecretStore::load_from(path);
        assert!(reloaded.has_secret("com.example.alpha", "api_key"));
        assert_eq!(
            reloaded
                .get_secret("com.example.alpha", "api_key")
                .as_deref(),
            Some("sk-live-987654321")
        );
        assert!(reloaded.delete_secret("com.example.alpha", "api_key"));
        assert!(!reloaded.has_secret("com.example.alpha", "api_key"));
        assert_eq!(reloaded.get_secret("com.example.alpha", "api_key"), None);
        assert!(!reloaded.delete_secret("com.example.alpha", "api_key"));
    }

    #[test]
    fn secret_store_cross_plugin_isolation_and_tamper_rejection() {
        let enc = protect_secret_for_plugin("com.example.plugin_a", "top-secret-token")
            .expect("protect");
        assert!(!enc.contains("top-secret-token"));
        assert_eq!(
            unprotect_secret_for_plugin("com.example.plugin_a", &enc).expect("unprotect owner"),
            "top-secret-token"
        );

        // Plugin A's ciphertext MUST NOT decrypt under Plugin B's entropy.
        assert!(
            unprotect_secret_for_plugin("com.example.plugin_b", &enc).is_err(),
            "cross-plugin DPAPI decryption must fail"
        );

        // Bit-flipped ciphertext must also fail.
        let mut bytes = B64.decode(&enc).expect("decode base64");
        let last = bytes.len() - 1;
        bytes[last] ^= 0x5A;
        assert!(unprotect_secret_for_plugin("com.example.plugin_a", &B64.encode(bytes)).is_err());

        // Also verify transplanting raw ciphertext inside a vault file under plugin B fails.
        let guard = ScopedTestDataDir::temp_unique("secret_transplant");
        let path = guard.root().join("secrets_dpapi.json");
        let mut store_a = SecretStore::load_from(path.clone());
        store_a
            .set_secret("com.example.plugin_a", "token", "only-for-a")
            .unwrap();
        let raw_a = store_a
            .raw_ciphertext("com.example.plugin_a", "token")
            .unwrap()
            .to_string();
        let transplanted = serde_json::json!({
            "schema_version": 1,
            "entries": {
                "com.example.plugin_b": { "token": raw_a }
            }
        });
        std::fs::write(&path, transplanted.to_string()).unwrap();
        let store_b = SecretStore::load_from(path);
        assert!(store_b.has_secret("com.example.plugin_b", "token"));
        assert_eq!(store_b.get_secret("com.example.plugin_b", "token"), None);
    }

    #[test]
    fn changing_a_setting_never_discards_a_file_it_cannot_use() {
        let guard = ScopedTestDataDir::temp_unique("plugin_cfg_edit");
        let store = PluginConfigStore::new(guard.root().join("plugin_configs"));
        let id = "com.example.cfg";
        let set = |k: &str| store.set(id, k, serde_json::json!(k));
        set("a").unwrap();
        set("b").unwrap();
        assert_eq!(store.read(id).unwrap().len(), 2);

        // Typed by hand, with a comma too many.
        let path = store.path_for(id).unwrap();
        std::fs::write(&path, "{\"a\": 1,}").unwrap();
        set("c").unwrap();
        assert_eq!(store.read(id).unwrap().len(), 1);
        let damaged = path.with_extension("json.damaged");
        assert_eq!(std::fs::read_to_string(&damaged).unwrap(), "{\"a\": 1,}");

        // Not even text.
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        set("d").unwrap();
        assert_eq!(std::fs::read(&damaged).unwrap(), [0xff, 0xfe, 0x00]);

        // There, but another program holds it.
        let before = std::fs::read(&path).unwrap();
        let held = hold(&path);
        assert!(set("e").is_err());
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        store.delete(id).unwrap();
        assert!(!path.exists() && !damaged.exists());
    }

    fn hold(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    #[test]
    fn a_damaged_vault_is_kept_when_a_secret_is_saved() {
        let guard = ScopedTestDataDir::temp_unique("vault_damaged");
        let path = guard.root().join("secrets_dpapi.json");
        std::fs::write(&path, "{\"entries\": {\"com.example.a\"").unwrap();
        SecretStore::update(&path, |s| s.set_secret("com.example.b", "key", "value")).unwrap();
        assert!(SecretStore::load_from(path.clone()).has_secret("com.example.b", "key"));
        let kept = std::fs::read_to_string(path.with_extension("json.damaged")).unwrap();
        assert!(kept.contains("com.example.a"));
    }

    #[test]
    fn a_file_that_was_never_read_is_moved_before_a_write_replaces_it() {
        let guard = ScopedTestDataDir::temp_unique("unread");
        let path = guard.root().join("state.json");
        let kept = guard.root().join("state.json.unread");
        std::fs::write(&path, "old").unwrap();

        let held = hold(&path);
        assert!(read_own_file(&path).is_err());
        assert!(atomic_write_bytes(&path, b"new").is_err(), "still held");
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");

        atomic_write_bytes(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read(&kept).unwrap(), b"old");

        // Read in the meantime: nothing to keep.
        std::fs::remove_file(&kept).unwrap();
        let held = hold(&path);
        assert!(read_own_file(&path).is_err());
        drop(held);
        assert_eq!(read_own_file(&path).unwrap(), b"new");
        atomic_write_bytes(&path, b"newer").unwrap();
        assert!(!kept.exists());
    }

    #[test]
    fn a_write_waits_for_a_reader_that_holds_the_file_for_a_moment() {
        let guard = ScopedTestDataDir::temp_unique("held_write");
        let path = guard.root().join("state.json");
        std::fs::write(&path, "old").unwrap();
        let held = hold(&path);
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(15));
            drop(held);
        });
        atomic_write_bytes(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(guard.root()).unwrap().count(), 1);
    }

    #[test]
    fn plugin_config_store_rejects_invalid_ids() {
        let guard = ScopedTestDataDir::temp_unique("cfg_store");
        let store = PluginConfigStore::new(guard.root().join("plugin_configs"));
        let map = serde_json::Map::new();
        assert!(store.write("../escape", &map).is_err());
        assert!(store.write("builtin.spoof", &map).is_err());
        assert!(store.write("con", &map).is_err());
        assert!(store.write("UpperCase", &map).is_err());
    }
}
