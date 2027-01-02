use once_cell::sync::Lazy;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

static INIT_ONCE: Once = Once::new();
static LOG_SINK: Lazy<Mutex<LoggerSink>> = Lazy::new(|| Mutex::new(LoggerSink::new()));
static LOG_DIR_CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
static CRASH_LOG_CHECKED: AtomicBool = AtomicBool::new(false);
static HAS_CRASH_LOG_CACHE: AtomicBool = AtomicBool::new(false);

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const LOG_BUF_CAPACITY: usize = 16 * 1024;
const LOG_FLUSH_INTERVAL: Duration = Duration::from_secs(2);

struct LoggerSink {
    writer: Option<BufWriter<File>>,
    path: Option<PathBuf>,
    bytes_written: u64,
    last_flush: Instant,
    dirty: bool,
}

impl LoggerSink {
    fn new() -> Self {
        Self {
            writer: None,
            path: None,
            bytes_written: 0,
            last_flush: Instant::now(),
            dirty: false,
        }
    }

    fn close_writer(&mut self) {
        if let Some(mut w) = self.writer.take() {
            let _ = w.flush();
        }
        self.path = None;
        self.dirty = false;
    }

    fn ensure_open(&mut self, path: &Path) -> bool {
        if self.writer.is_some() && self.path.as_deref() == Some(path) {
            return true;
        }
        self.close_writer();
        let initial_len = rotate_if_large_closed(path);
        match OpenOptions::new().create(true).append(true).open(path) {
            Ok(f) => {
                self.writer = Some(BufWriter::with_capacity(LOG_BUF_CAPACITY, f));
                self.path = Some(path.to_path_buf());
                self.bytes_written = initial_len;
                self.last_flush = Instant::now();
                self.dirty = false;
                true
            }
            Err(_) => false,
        }
    }

    fn rotate_if_needed(&mut self, path: &Path, incoming_len: usize) {
        if self.bytes_written.saturating_add(incoming_len as u64) >= MAX_LOG_BYTES {
            // Release open Windows file handle before renaming to prevent sharing violations.
            self.close_writer();
            let prev = path.with_file_name("amlight.prev.log");
            let _ = fs::remove_file(&prev);
            let _ = fs::rename(path, &prev);
            self.bytes_written = 0;
        }
    }

    fn write_bytes(&mut self, path: &Path, data: &[u8], force_flush: bool, sync_disk: bool) {
        self.rotate_if_needed(path, data.len());
        if !self.ensure_open(path) {
            return;
        }
        if let Some(ref mut w) = self.writer {
            if w.write_all(data).is_ok() {
                self.bytes_written = self.bytes_written.saturating_add(data.len() as u64);
                self.dirty = true;
                let periodic_due = self.last_flush.elapsed() >= LOG_FLUSH_INTERVAL;
                if force_flush || sync_disk || periodic_due {
                    let _ = w.flush();
                    if sync_disk {
                        let _ = w.get_ref().sync_all();
                    }
                    self.last_flush = Instant::now();
                    self.dirty = false;
                }
            }
        }
    }

    fn flush_now(&mut self, sync_disk: bool) {
        if let Some(ref mut w) = self.writer {
            if self.dirty || sync_disk {
                let _ = w.flush();
                if sync_disk {
                    let _ = w.get_ref().sync_all();
                }
                self.last_flush = Instant::now();
                self.dirty = false;
            }
        }
    }
}

fn env_test_log_dir() -> Option<PathBuf> {
    let val = std::env::var_os("AM_LIGHT_TEST_LOG_DIR")?;
    if val.is_empty() {
        return None;
    }
    Some(PathBuf::from(val))
}

fn is_test_thread_name(name: &str) -> bool {
    name.starts_with("tests::") || name.contains("::tests::")
}

/// Detects Cargo test harness executables reliably even when `am_light_lib` itself is compiled
/// WITHOUT `#[cfg(test)]` (e.g. `cargo test --bin AM-Light`), without false-matching production
/// `AM-Light.exe`.
fn is_cargo_test_exe_path(exe: &Path) -> bool {
    let in_deps_dir = exe
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|dir| dir.eq_ignore_ascii_case("deps"));
    if in_deps_dir {
        return true;
    }
    if let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) {
        let lower = stem.to_ascii_lowercase();
        let has_hex_hash = lower
            .rsplit('-')
            .next()
            .is_some_and(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let in_cargo_build_out = exe
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .is_some_and(|dir| dir.eq_ignore_ascii_case("out"))
            && exe
                .components()
                .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("build"));
        if has_hex_hash && in_cargo_build_out {
            return true;
        }
        if lower.starts_with("am_light-") || lower.starts_with("am_light_lib-") {
            return true;
        }
        if lower.starts_with("am-light-") && has_hex_hash {
            return true;
        }
    }
    false
}

fn has_cargo_test_args() -> bool {
    std::env::args().skip(1).any(|arg| {
        arg == "--test-threads"
            || arg.starts_with("--test-threads=")
            || arg == "--nocapture"
            || arg == "--exact"
            || arg == "--show-output"
    })
}

/// Returns `true` whenever running inside unit/integration tests (lib or bin crate), so logging
/// and panic hooks NEVER touch `%APPDATA%\AMLight\logs\`.
pub fn is_test_sandbox_mode() -> bool {
    if cfg!(test) || env_test_log_dir().is_some() {
        return true;
    }
    if std::thread::current()
        .name()
        .is_some_and(is_test_thread_name)
    {
        return true;
    }
    if std::env::current_exe()
        .ok()
        .is_some_and(|p| is_cargo_test_exe_path(&p))
    {
        return true;
    }
    has_cargo_test_args()
}

fn test_sandbox_log_dir() -> PathBuf {
    let dir = env_test_log_dir()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("am_light_test_logs_{}", std::process::id())));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn production_appdata_log_dir() -> Option<PathBuf> {
    crate::paths::logs_dir()
}

pub fn log_dir() -> Option<PathBuf> {
    if let Some(dir) = env_test_log_dir() {
        let _ = fs::create_dir_all(&dir);
        return Some(dir);
    }
    if std::thread::current()
        .name()
        .is_some_and(is_test_thread_name)
    {
        return Some(test_sandbox_log_dir());
    }
    LOG_DIR_CACHE
        .get_or_init(|| {
            if is_test_sandbox_mode() {
                return Some(test_sandbox_log_dir());
            }
            let dir = production_appdata_log_dir()?;
            let _ = fs::create_dir_all(&dir);
            Some(dir)
        })
        .clone()
}

/// Pure helper returning `true` when crash log contents contain a unit-test thread signature
/// (e.g. `(tests::test_`), distinguishing test-polluted crash files from real user crashes.
pub fn is_polluted_test_crash_log_content(content: &str) -> bool {
    content.contains("(tests::test_") || content.contains("(tests::")
}

/// Deletes a polluted test `crash_latest.log` at `path` ONLY if it exists and contains a unit-test
/// thread signature (`(tests::test_`). Real production crash logs and all other files are untouched.
pub fn purge_polluted_test_crash_log_at(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    if !is_polluted_test_crash_log_content(&text) {
        return false;
    }
    if fs::remove_file(path).is_ok() {
        if crash_log_path().as_deref() == Some(path) {
            HAS_CRASH_LOG_CACHE.store(false, Ordering::Release);
            CRASH_LOG_CHECKED.store(true, Ordering::Release);
        }
        true
    } else {
        false
    }
}

/// Inspects `%APPDATA%\AMLight\logs\crash_latest.log` and removes ONLY that file if it was
/// polluted by a unit test thread (`(tests::test_`), updating `HAS_CRASH_LOG_CACHE`.
/// NEVER touches `settings_v2.json` or real non-test crash logs.
pub fn purge_polluted_test_crash_log_in_appdata() -> bool {
    let Some(dir) = production_appdata_log_dir() else {
        return false;
    };
    let path = dir.join("crash_latest.log");
    let removed = purge_polluted_test_crash_log_at(&path);
    if removed && !is_test_sandbox_mode() {
        HAS_CRASH_LOG_CACHE.store(false, Ordering::Release);
        CRASH_LOG_CHECKED.store(true, Ordering::Release);
    }
    removed
}

pub fn log_file_path() -> Option<PathBuf> {
    Some(log_dir()?.join("amlight.log"))
}

pub fn crash_log_path() -> Option<PathBuf> {
    Some(log_dir()?.join("crash_latest.log"))
}

pub fn hang_log_path() -> Option<PathBuf> {
    Some(log_dir()?.join("hang_latest.log"))
}

pub fn refresh_crash_log_cache() -> bool {
    let has_crash = crash_log_path()
        .and_then(|p| fs::metadata(p).ok())
        .is_some_and(|m| m.len() > 0);
    let has_hang = hang_log_path()
        .and_then(|p| fs::metadata(p).ok())
        .is_some_and(|m| m.len() > 0);
    let exists = has_crash || has_hang;
    HAS_CRASH_LOG_CACHE.store(exists, Ordering::Release);
    CRASH_LOG_CHECKED.store(true, Ordering::Release);
    exists
}

fn inspect_report_file(path: PathBuf, is_hang: bool) -> Option<(PathBuf, std::time::SystemTime, u64, bool)> {
    let meta = fs::metadata(&path).ok()?;
    if meta.len() == 0 {
        return None;
    }
    let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
    let mtime_secs = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some((path, modified, mtime_secs, is_hang))
}

/// Inspects `dir` for `crash_latest.log` and `hang_latest.log`, returning
/// `(path, unix_mtime_secs, is_hang)` for the newest non-empty report.
pub fn latest_crash_or_hang_report_in(dir: &Path) -> Option<(PathBuf, u64, bool)> {
    let crash = inspect_report_file(dir.join("crash_latest.log"), false);
    let hang = inspect_report_file(dir.join("hang_latest.log"), true);
    let chosen = match (crash, hang) {
        (None, None) => return None,
        (Some(c), None) => c,
        (None, Some(h)) => h,
        (Some(c), Some(h)) => {
            if h.1 >= c.1 {
                h
            } else {
                c
            }
        }
    };
    Some((chosen.0, chosen.2, chosen.3))
}

/// Returns `(path, unix_mtime_secs, is_hang)` for the newest non-empty crash or hang report
/// in the active log directory.
pub fn latest_crash_or_hang_report() -> Option<(PathBuf, u64, bool)> {
    let dir = log_dir()?;
    latest_crash_or_hang_report_in(&dir)
}

/// Returns `Some((path, unix_mtime_secs, is_hang))` when `dir` contains a crash or hang report
/// newer than `last_seen_mtime_secs`.
pub fn has_unseen_crash_or_hang_log_in(
    dir: &Path,
    last_seen_mtime_secs: u64,
) -> Option<(PathBuf, u64, bool)> {
    let (path, mtime, is_hang) = latest_crash_or_hang_report_in(dir)?;
    if mtime > last_seen_mtime_secs {
        Some((path, mtime, is_hang))
    } else {
        None
    }
}

/// Returns `Some((path, unix_mtime_secs, is_hang))` when the active log directory contains a
/// crash or hang report newer than `last_seen_mtime_secs`.
pub fn has_unseen_crash_or_hang_log(last_seen_mtime_secs: u64) -> Option<(PathBuf, u64, bool)> {
    let dir = log_dir()?;
    has_unseen_crash_or_hang_log_in(&dir, last_seen_mtime_secs)
}

pub fn has_recent_crash_log() -> bool {
    if CRASH_LOG_CHECKED.load(Ordering::Acquire) {
        return HAS_CRASH_LOG_CACHE.load(Ordering::Acquire);
    }
    refresh_crash_log_cache()
}

#[cfg(target_os = "windows")]
pub(crate) fn format_local_timestamp() -> String {
    unsafe {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let st = GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
        )
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn format_local_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix:{secs}")
}

#[cfg(target_os = "windows")]
fn current_tid() -> u32 {
    unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}

#[cfg(not(target_os = "windows"))]
fn current_tid() -> u32 {
    0
}

fn rotate_if_large_closed(path: &Path) -> u64 {
    if let Ok(meta) = fs::metadata(path) {
        let len = meta.len();
        if len >= MAX_LOG_BYTES {
            let prev = path.with_file_name("amlight.prev.log");
            let _ = fs::remove_file(&prev);
            let _ = fs::rename(path, prev);
            return 0;
        }
        return len;
    }
    0
}

/// Removes the query and any `user:password@` from web addresses. Both can hold sign-in data, network
/// errors repeat the address, and people attach this log to public bug reports.
fn without_url_secrets(msg: &str) -> std::borrow::Cow<'_, str> {
    if !msg.contains("://") {
        return msg.into();
    }
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | '`'))
            .unwrap_or(tail.len());
        let (url, after) = tail.split_at(end);
        let host_end = url.find(['/', '?', '#']).unwrap_or(url.len());
        let url = url[..host_end].rfind('@').map_or(url, |at| &url[at + 1..]);
        match url.split_once('?') {
            Some((address, _)) => {
                out.push_str(address);
                out.push_str("?…");
            }
            None => out.push_str(url),
        }
        rest = after;
    }
    out.push_str(rest);
    out.into()
}

fn append_line(level: &str, tag: &str, msg: &str, force_flush: bool, sync_disk: bool) {
    let Some(path) = log_file_path() else {
        return;
    };
    let line = format!(
        "[{}] [PID:{} TID:{}] [{}] [{}] {}\r\n",
        format_local_timestamp(),
        std::process::id(),
        current_tid(),
        level,
        tag,
        without_url_secrets(msg)
    );
    if let Ok(mut sink) = LOG_SINK.lock() {
        sink.write_bytes(&path, line.as_bytes(), force_flush, sync_disk);
    }
}

fn write_crash_report_to_dir(dir: &Path, report: &str, update_cache: bool) {
    let report = &*without_url_secrets(report);
    let crash_p = dir.join("crash_latest.log");
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&crash_p)
    {
        let _ = f.write_all(report.as_bytes());
        let _ = f.flush();
        let _ = f.sync_all();
        if update_cache {
            HAS_CRASH_LOG_CACHE.store(true, Ordering::Release);
            CRASH_LOG_CHECKED.store(true, Ordering::Release);
        }
    }
    let log_p = dir.join("amlight.log");
    match LOG_SINK.try_lock() {
        Ok(mut sink) => {
            sink.write_bytes(&log_p, report.as_bytes(), true, true);
        }
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            let mut sink = poisoned.into_inner();
            sink.write_bytes(&log_p, report.as_bytes(), true, true);
        }
        Err(std::sync::TryLockError::WouldBlock) => {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_p) {
                let _ = f.write_all(report.as_bytes());
                let _ = f.flush();
                let _ = f.sync_all();
            }
        }
    }
}

fn write_crash_report(report: &str) {
    if let Some(dir) = log_dir() {
        write_crash_report_to_dir(&dir, report, true);
    }
}

/// Lock-free / `try_lock`-only hang report writer targeting `dir/hang_latest.log` (with `sync_all()`)
/// and best-effort appending to `dir/amlight.log`. NEVER blocks on `LOG_SINK`.
pub fn write_hang_report_to_dir(dir: &Path, report: &str) -> Option<PathBuf> {
    let report = &*without_url_secrets(report);
    let _ = fs::create_dir_all(dir);
    let hang_p = dir.join("hang_latest.log");
    let mut wrote_hang = false;
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&hang_p)
    {
        if f.write_all(report.as_bytes()).is_ok() {
            let _ = f.flush();
            let _ = f.sync_all();
            wrote_hang = true;
        }
    }

    let is_active_dir = log_dir().as_deref() == Some(dir);
    if wrote_hang && is_active_dir {
        HAS_CRASH_LOG_CACHE.store(true, Ordering::Release);
        CRASH_LOG_CHECKED.store(true, Ordering::Release);
    }

    let log_p = dir.join("amlight.log");
    if is_active_dir {
        match LOG_SINK.try_lock() {
            Ok(mut sink) => {
                sink.write_bytes(&log_p, report.as_bytes(), true, true);
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                let mut sink = poisoned.into_inner();
                sink.write_bytes(&log_p, report.as_bytes(), true, true);
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                // Hung thread may be holding `LOG_SINK`; append directly without blocking.
                if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_p) {
                    let _ = f.write_all(report.as_bytes());
                    let _ = f.flush();
                    let _ = f.sync_all();
                }
            }
        }
    } else if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_p) {
        let _ = f.write_all(report.as_bytes());
        let _ = f.flush();
        let _ = f.sync_all();
    }

    if wrote_hang {
        Some(hang_p)
    } else {
        None
    }
}

/// Writes `%APPDATA%\AMLight\logs\hang_latest.log` (or the test sandbox equivalent) with `sync_all()`
/// and best-effort appends to `amlight.log` via `LOG_SINK.try_lock()` so it NEVER blocks on a hung
/// UI thread holding `LOG_SINK`.
pub fn write_hang_report(report: &str) -> Option<PathBuf> {
    let dir = log_dir()?;
    write_hang_report_to_dir(&dir, report)
}

pub fn info(tag: &str, msg: &str) {
    let flush_on_lifecycle = matches!(tag, "boot" | "window" | "exit");
    append_line("INFO", tag, msg, flush_on_lifecycle, false);
}

pub fn warn(tag: &str, msg: &str) {
    append_line("WARN", tag, msg, true, false);
}

pub fn error(tag: &str, msg: &str) {
    // Flush immediately for durability, but avoid `File::sync_all()` on non-crash errors
    // so slow disks never stall `LOG_SINK` across UI/worker threads.
    append_line("ERROR", tag, msg, true, false);
}

/// Flushes any buffered log lines held in the persistent `BufWriter<File>`.
pub fn flush() {
    if let Ok(mut sink) = LOG_SINK.lock() {
        sink.flush_now(false);
    }
}

/// Best-effort non-blocking flush for watchdog abort paths: NEVER blocks if `LOG_SINK` is held.
pub fn try_flush_nonblocking(sync_disk: bool) {
    if let Ok(mut sink) = LOG_SINK.try_lock() {
        sink.flush_now(sync_disk);
    }
}

/// Returns `true` when the persistent buffered log file handle is currently open.
pub fn is_persistent_writer_open() -> bool {
    LOG_SINK
        .lock()
        .map(|sink| sink.writer.is_some())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn unhandled_exception_filter(
    info: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::Diagnostics::Debug::EXCEPTION_CONTINUE_SEARCH;
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };

    let (code, addr, rip, rsp) = if !info.is_null() {
        let rec = (*info).ExceptionRecord;
        let ctx = (*info).ContextRecord;
        let (c, a) = if !rec.is_null() {
            ((*rec).ExceptionCode.0 as u32, (*rec).ExceptionAddress as usize)
        } else {
            (0, 0)
        };
        #[cfg(target_arch = "x86_64")]
        let (r_ip, r_sp) = if !ctx.is_null() {
            ((*ctx).Rip as usize, (*ctx).Rsp as usize)
        } else {
            (0, 0)
        };
        #[cfg(not(target_arch = "x86_64"))]
        let (r_ip, r_sp) = (0usize, 0usize);
        (c, a, r_ip, r_sp)
    } else {
        (0, 0, 0, 0)
    };

    let mut mod_desc = format!("0x{addr:016X}");
    if addr != 0 {
        let mut hmod = HMODULE::default();
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, PCWSTR(addr as *const u16), &mut hmod).is_ok()
            && !hmod.0.is_null()
        {
            let mut buf = [0u16; 260];
            let len = GetModuleFileNameW(Some(hmod), &mut buf) as usize;
            let full = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
            let base_name = std::path::Path::new(&full)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown");
            let rva = addr.saturating_sub(hmod.0 as usize);
            mod_desc = format!("{base_name}+0x{rva:X}");
        }
    }

    let bt = std::backtrace::Backtrace::force_capture();
    let report = format!(
        "================ AM LIGHT FATAL EXCEPTION ================\r\n\
         Time    : {}\r\n\
         Version : v{}\r\n\
         PID/TID : {} / {}\r\n\
         Code    : 0x{:08X}\r\n\
         Fault   : {} (RIP=0x{:016X}, RSP=0x{:016X})\r\n\
         Backtrace:\r\n{}\r\n\
         ==========================================================\r\n",
        format_local_timestamp(),
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        current_tid(),
        code,
        mod_desc,
        rip,
        rsp,
        bt
    );
    write_crash_report(&report);
    EXCEPTION_CONTINUE_SEARCH
}

/// Initializes rolling file logger, Rust panic hook (persisting panic location & backtrace before
/// `panic = "abort"` terminates), and Win32 `SetUnhandledExceptionFilter`.
/// In production mode, purges any legacy unit-test-polluted `%APPDATA%\AMLight\logs\crash_latest.log`.
pub fn init() {
    INIT_ONCE.call_once(|| {
        if !is_test_sandbox_mode() {
            let _ = purge_polluted_test_crash_log_in_appdata();
            let _ = refresh_crash_log_cache();
        }

        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            let thread = std::thread::current();
            let tname = thread.name().unwrap_or("<unnamed>");
            let loc = panic_info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            let bt = std::backtrace::Backtrace::force_capture();
            let report = format!(
                "================ AM LIGHT RUST PANIC ================\r\n\
                 Time     : {}\r\n\
                 Version  : v{}\r\n\
                 PID/TID  : {} / {} ({})\r\n\
                 Location : {}\r\n\
                 Message  : {}\r\n\
                 Backtrace:\r\n{}\r\n\
                 =====================================================\r\n",
                format_local_timestamp(),
                env!("CARGO_PKG_VERSION"),
                std::process::id(),
                current_tid(),
                tname,
                loc,
                payload,
                bt
            );
            // P1-5: NEVER write test-thread or test-sandbox panics into `%APPDATA%\AMLight\logs\`.
            if is_test_thread_name(tname) || is_test_sandbox_mode() {
                let sandbox = test_sandbox_log_dir();
                write_crash_report_to_dir(&sandbox, &report, is_test_sandbox_mode());
            } else {
                write_crash_report(&report);
            }
            prev_hook(panic_info);
        }));

        #[cfg(target_os = "windows")]
        unsafe {
            windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(
                unhandled_exception_filter,
            ));
        }

        info(
            "boot",
            &format!("AM Light v{} logger initialized", env!("CARGO_PKG_VERSION")),
        );
    });
}

/// Alias for `init()`.
pub fn init_logger() {
    init();
}

pub fn open_logs_folder() -> Result<(), String> {
    let dir = log_dir().ok_or_else(|| "无法定位本地日志目录".to_string())?;
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let op = HSTRING::from("open");
        let target = HSTRING::from(dir.to_string_lossy().as_ref());
        let _ = ShellExecuteW(None, &op, &target, None, None, SW_SHOWNORMAL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn make_temp_log_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "am_light_logger_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn web_addresses_are_logged_without_sign_in_data() {
        assert_eq!(
            without_url_secrets("failed for url (http://nas:4533/rest/ping.view?u=me&t=ab&s=cd): timeout"),
            "failed for url (http://nas:4533/rest/ping.view?…): timeout"
        );
        assert_eq!(
            without_url_secrets("https://me:pw@host/a@b.mp3 and https://x.com/y 你好"),
            "https://host/a@b.mp3 and https://x.com/y 你好"
        );
        assert_eq!(without_url_secrets("why? because"), "why? because");
    }

    #[test]
    fn write_hang_report_to_dir_writes_hang_and_appends_log_without_blocking() {
        let dir = make_temp_log_dir("hang_write");
        let sample = "=== AM LIGHT HANG REPORT ===\r\nStage: Render\r\n";

        // Hold `LOG_SINK` across the call to verify `write_hang_report_to_dir` never blocks on it.
        let _held_sink = LOG_SINK.lock().expect("lock LOG_SINK for non-blocking test");
        let written = write_hang_report_to_dir(&dir, sample).expect("hang report path");
        drop(_held_sink);

        assert_eq!(written, dir.join("hang_latest.log"));
        let hang_text = fs::read_to_string(&written).expect("read hang_latest.log");
        assert_eq!(hang_text, sample);

        let main_log = fs::read_to_string(dir.join("amlight.log")).expect("read amlight.log");
        assert!(main_log.contains("Stage: Render"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_crash_or_hang_report_selects_newest_non_empty_file() {
        let dir = make_temp_log_dir("latest_report");
        assert!(latest_crash_or_hang_report_in(&dir).is_none());

        // Empty files must be ignored.
        fs::write(dir.join("crash_latest.log"), b"").expect("empty crash");
        fs::write(dir.join("hang_latest.log"), b"").expect("empty hang");
        assert!(latest_crash_or_hang_report_in(&dir).is_none());

        let t_old = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
        let t_new = UNIX_EPOCH + Duration::from_secs(1_700_000_200);

        let crash_p = dir.join("crash_latest.log");
        let hang_p = dir.join("hang_latest.log");

        // Crash only
        {
            let mut f = File::create(&crash_p).expect("create crash");
            f.write_all(b"crash report").expect("write crash");
            f.set_modified(t_old).expect("set crash mtime");
        }
        let (p, mtime, is_hang) =
            latest_crash_or_hang_report_in(&dir).expect("crash report detected");
        assert_eq!(p, crash_p);
        assert_eq!(mtime, 1_700_000_100);
        assert!(!is_hang);

        // Newer hang beats older crash
        {
            let mut f = File::create(&hang_p).expect("create hang");
            f.write_all(b"hang report").expect("write hang");
            f.set_modified(t_new).expect("set hang mtime");
        }
        let (p, mtime, is_hang) =
            latest_crash_or_hang_report_in(&dir).expect("newer hang detected");
        assert_eq!(p, hang_p);
        assert_eq!(mtime, 1_700_000_200);
        assert!(is_hang);

        // Unseen threshold gating
        assert!(has_unseen_crash_or_hang_log_in(&dir, 1_700_000_199).is_some());
        assert!(has_unseen_crash_or_hang_log_in(&dir, 1_700_000_200).is_none());
        assert!(has_unseen_crash_or_hang_log_in(&dir, 1_700_000_250).is_none());

        // Newer crash beats older hang
        let t_newest = UNIX_EPOCH + Duration::from_secs(1_700_000_300);
        {
            let f = OpenOptions::new().write(true).open(&crash_p).expect("open crash");
            f.set_modified(t_newest).expect("set newest crash mtime");
        }
        let (p, mtime, is_hang) =
            latest_crash_or_hang_report_in(&dir).expect("newest crash detected");
        assert_eq!(p, crash_p);
        assert_eq!(mtime, 1_700_000_300);
        assert!(!is_hang);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_blocking_try_flush_does_not_deadlock_when_log_sink_is_held() {
        let _guard = LOG_SINK.lock().expect("lock LOG_SINK");
        // Must return immediately without blocking.
        try_flush_nonblocking(false);
    }
}
