use crate::sync_guard::{self, AtomicStaticStr, HeldLockInfo};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Polling cadence of the background UI freeze watchdog (zero wakeups to `GetMessageW` when idle).
pub const WATCHDOG_POLL_INTERVAL_MS: u64 = 1000;
/// Continuous UI-busy duration before confirming responsiveness via `SendMessageTimeoutW`.
pub const WATCHDOG_HANG_THRESHOLD_MS: u64 = 3500;
/// Confirmation probe timeout (`SendMessageTimeoutW`), yielding ~5.0s total freeze threshold.
pub const WATCHDOG_PROBE_TIMEOUT_MS: u32 = 1500;
/// Wall-clock delta above which a 1000ms watchdog sleep is treated as OS sleep/hibernate/pause.
pub const WATCHDOG_SLEEP_JUMP_MS: u64 = 2500;
/// Extra grace period granted when the user clicks "Retry" in the freeze diagnostic dialog.
pub const WATCHDOG_RETRY_COOLDOWN_MS: u64 = 10_000;
/// Self-recovered transient UI stall duration that emits a structured `logger::warn`.
pub const TRANSIENT_STALL_WARN_MS: u64 = 2000;
/// Process exit code used when the user chooses Abort in the freeze diagnostic dialog.
pub const WATCHDOG_ABORT_EXIT_CODE: u32 = 0xDEAD_0001;
/// Maximum time `stop_ui_watchdog()` waits for `am-ui-watchdog` to exit cleanly before detaching.
pub const WATCHDOG_STOP_JOIN_TIMEOUT_MS: u64 = 150;

/// Execution stage of the Win32 UI thread for hang forensics.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiStage {
    Idle = 0,
    WndProc = 1,
    Drain = 2,
    Render = 3,
    Action = 4,
    Destroy = 5,
}

impl UiStage {
    #[inline]
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::WndProc,
            2 => Self::Drain,
            3 => Self::Render,
            4 => Self::Action,
            5 => Self::Destroy,
            _ => Self::Idle,
        }
    }

    #[inline]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::WndProc => "WndProc",
            Self::Drain => "Drain",
            Self::Render => "Render",
            Self::Action => "Action",
            Self::Destroy => "Destroy",
        }
    }
}

impl fmt::Display for UiStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

static UI_BUSY_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static UI_STAGE: AtomicU32 = AtomicU32::new(UiStage::Idle as u32);
static UI_LAST_MSG: AtomicU32 = AtomicU32::new(0);
static UI_BUSY_DEPTH: AtomicU32 = AtomicU32::new(0);
static UI_LAST_ACTION: AtomicStaticStr = AtomicStaticStr::new();

static UI_MODAL_DEPTH: AtomicU32 = AtomicU32::new(0);
static UI_MODAL_SIZEMOVE: AtomicBool = AtomicBool::new(false);
static UI_MODAL_MENU: AtomicBool = AtomicBool::new(false);

static WATCHDOG_SHUTDOWN: AtomicBool = AtomicBool::new(false);
static WATCHDOG_RUNNING: AtomicBool = AtomicBool::new(false);

struct WatchdogWake {
    lock: Mutex<bool>,
    cvar: Condvar,
}

struct WatchdogThreadState {
    handle: std::thread::JoinHandle<()>,
    exited: Arc<(Mutex<bool>, Condvar)>,
}

struct WatchdogExitGuard {
    exited: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for WatchdogExitGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.exited;
        let mut done = lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        WATCHDOG_RUNNING.store(false, Ordering::Release);
        *done = true;
        cvar.notify_all();
    }
}

static WATCHDOG_WAKE: OnceLock<WatchdogWake> = OnceLock::new();
static WATCHDOG_THREAD: OnceLock<Mutex<Option<WatchdogThreadState>>> = OnceLock::new();

fn watchdog_wake() -> &'static WatchdogWake {
    WATCHDOG_WAKE.get_or_init(|| WatchdogWake {
        lock: Mutex::new(false),
        cvar: Condvar::new(),
    })
}

fn watchdog_thread_slot() -> &'static Mutex<Option<WatchdogThreadState>> {
    WATCHDOG_THREAD.get_or_init(|| Mutex::new(None))
}

fn wait_for_exit_signal(exited: &(Mutex<bool>, Condvar), timeout: Duration) -> bool {
    let (lock, cvar) = exited;
    let deadline = Instant::now() + timeout;
    let mut done = lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while !*done {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let (next_done, _) = cvar
            .wait_timeout(done, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        done = next_done;
    }
    true
}

/// Atomically decrements `atom` saturating at `0`, returning the previous value.
#[inline]
fn saturating_dec_u32(atom: &AtomicU32) -> u32 {
    let mut cur = atom.load(Ordering::Acquire);
    loop {
        let next = cur.saturating_sub(1);
        match atom.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(prev) => return prev,
            Err(observed) => cur = observed,
        }
    }
}

/// Pure helper returning `Some(elapsed_ms)` when a completed UI busy section qualifies as a
/// self-recovered transient stall warning (`>= 2000ms` while not modal-paused).
#[inline]
pub fn evaluate_transient_stall(
    busy_since_ms: u64,
    now_ms: u64,
    modal_paused: bool,
) -> Option<u64> {
    if busy_since_ms == 0 || modal_paused {
        return None;
    }
    let elapsed = now_ms.saturating_sub(busy_since_ms);
    if elapsed >= TRANSIENT_STALL_WARN_MS {
        Some(elapsed)
    } else {
        None
    }
}

/// RAII guard returned by `begin_ui_busy`; clears busy state when the outermost guard drops and
/// logs a structured warning if a transient stall (`>= 2000ms`) recovered on its own.
#[must_use = "hold UiBusyGuard for the duration of the UI work section"]
pub struct UiBusyGuard {
    prev_stage: UiStage,
    prev_msg: u32,
    active: bool,
}

impl UiBusyGuard {
    /// Explicitly completes this busy guard before scope exit.
    pub fn finish(mut self) {
        self.complete();
    }

    fn complete(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let prev = saturating_dec_u32(&UI_BUSY_DEPTH);
        if prev <= 1 {
            finish_outer_ui_busy();
        } else {
            UI_STAGE.store(self.prev_stage as u32, Ordering::Release);
            UI_LAST_MSG.store(self.prev_msg, Ordering::Release);
        }
    }
}

impl Drop for UiBusyGuard {
    fn drop(&mut self) {
        self.complete();
    }
}

/// Marks the UI thread as actively processing `stage` (with optional Win32 `msg` code).
/// Nested calls preserve the outermost `UI_BUSY_SINCE_MS` timestamp while updating `UI_STAGE`.
#[must_use = "bind the returned UiBusyGuard (e.g. `let _busy = begin_ui_busy(...)`)"]
pub fn begin_ui_busy(stage: UiStage, msg: u32) -> UiBusyGuard {
    let prev_depth = UI_BUSY_DEPTH.fetch_add(1, Ordering::AcqRel);
    let prev_stage = UiStage::from_u32(UI_STAGE.swap(stage as u32, Ordering::AcqRel));
    let prev_msg = if prev_depth == 0 || msg != 0 {
        UI_LAST_MSG.swap(msg, Ordering::AcqRel)
    } else {
        UI_LAST_MSG.load(Ordering::Acquire)
    };
    if !is_modal_paused() {
        let now = sync_guard::unbiased_now_ms();
        let _ = UI_BUSY_SINCE_MS.compare_exchange(0, now, Ordering::AcqRel, Ordering::Acquire);
    }
    UiBusyGuard {
        prev_stage,
        prev_msg,
        active: true,
    }
}

fn finish_outer_ui_busy() {
    let since = UI_BUSY_SINCE_MS.swap(0, Ordering::AcqRel);
    let stage = UiStage::from_u32(UI_STAGE.swap(UiStage::Idle as u32, Ordering::AcqRel));
    let msg = UI_LAST_MSG.load(Ordering::Acquire);
    let now = sync_guard::unbiased_now_ms();
    if let Some(elapsed) = evaluate_transient_stall(since, now, is_modal_paused()) {
        let action = last_ui_action();
        let action_label = if action.is_empty() { "<none>" } else { action };
        crate::logger::warn(
            "watchdog",
            &format!(
                "主线程短暂卡顿已自行恢复: stage={} msg=0x{:04X} action={} elapsed={}ms",
                stage.as_str(),
                msg,
                action_label,
                elapsed
            ),
        );
    }
}

/// Clears UI busy tracking explicitly (safe alongside or independent of `UiBusyGuard`).
/// If the busy span exceeded `2000ms` outside modal pauses, logs a structured `logger::warn`.
pub fn end_ui_busy() {
    UI_BUSY_DEPTH.store(0, Ordering::Release);
    finish_outer_ui_busy();
}

/// Records the most recent UI action label lock-free for hang forensics.
#[inline]
pub fn record_ui_action(label: &'static str) {
    UI_LAST_ACTION.store(label);
}

/// Returns the most recently recorded UI action label (empty string if none).
#[inline]
pub fn last_ui_action() -> &'static str {
    UI_LAST_ACTION.load()
}

/// Returns the current `UiStage` snapshot.
#[inline]
pub fn current_ui_stage() -> UiStage {
    UiStage::from_u32(UI_STAGE.load(Ordering::Acquire))
}

/// Returns the current `UI_BUSY_SINCE_MS` value (`0` when idle).
#[inline]
pub fn current_ui_busy_since_ms() -> u64 {
    UI_BUSY_SINCE_MS.load(Ordering::Acquire)
}

/// RAII guard pausing watchdog freeze detection while inside a modal OS loop (file picker,
/// `TrackPopupMenu`, `MessageBoxW`, etc.). Decrements `UI_MODAL_DEPTH` via saturating CAS on drop.
#[must_use = "hold ModalPauseGuard for the duration of the modal UI operation"]
pub struct ModalPauseGuard {
    active: bool,
}

impl Drop for ModalPauseGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = saturating_dec_u32(&UI_MODAL_DEPTH);
        // Reset busy start so time spent inside a modal OS dialog is never billed to the caller.
        UI_BUSY_SINCE_MS.store(0, Ordering::Release);
    }
}

/// Enters a scoped modal pause, incrementing `UI_MODAL_DEPTH` and resetting `UI_BUSY_SINCE_MS = 0`.
#[must_use = "bind ModalPauseGuard for the duration of the modal call"]
pub fn enter_modal_pause() -> ModalPauseGuard {
    UI_MODAL_DEPTH.fetch_add(1, Ordering::AcqRel);
    UI_BUSY_SINCE_MS.store(0, Ordering::Release);
    ModalPauseGuard { active: true }
}

/// Updates the `WM_ENTERSIZEMOVE` / `WM_EXITSIZEMOVE` modal flag independently of `UI_MODAL_DEPTH`
/// so unbalanced Win32 messages can never underflow `UI_MODAL_DEPTH`.
pub fn set_modal_sizemove(active: bool) {
    UI_MODAL_SIZEMOVE.store(active, Ordering::Release);
    UI_BUSY_SINCE_MS.store(0, Ordering::Release);
}

/// Updates the `WM_ENTERMENULOOP` / `WM_EXITMENULOOP` modal flag independently of `UI_MODAL_DEPTH`
/// so unbalanced Win32 messages can never underflow `UI_MODAL_DEPTH`.
pub fn set_modal_menu(active: bool) {
    UI_MODAL_MENU.store(active, Ordering::Release);
    UI_BUSY_SINCE_MS.store(0, Ordering::Release);
}

/// Clears stuck resize/move or menu modal flags when Win32 cancels modal mode (`WM_CANCELMODE`)
/// or tears down the window (`WM_DESTROY`), without touching RAII-managed `UI_MODAL_DEPTH`.
/// Intentionally NOT invoked on `WM_CAPTURECHANGED`, which Windows fires legitimately inside
/// active modal menus and resize/move loops.
pub fn clear_stuck_modal_flags_on_cancel_mode() {
    let was_sizemove = UI_MODAL_SIZEMOVE.swap(false, Ordering::AcqRel);
    let was_menu = UI_MODAL_MENU.swap(false, Ordering::AcqRel);
    if was_sizemove || was_menu {
        UI_BUSY_SINCE_MS.store(0, Ordering::Release);
    }
}

/// Returns `true` whenever any RAII modal pause or Win32 sizemove/menu modal loop is active.
#[inline]
pub fn is_modal_paused() -> bool {
    UI_MODAL_DEPTH.load(Ordering::Acquire) > 0
        || UI_MODAL_SIZEMOVE.load(Ordering::Acquire)
        || UI_MODAL_MENU.load(Ordering::Acquire)
}

/// Pure testable hang-trigger predicate:
/// returns `false` when idle (`busy_since_ms == 0`), modal-paused, after an OS sleep/hibernate
/// wall-clock jump (`wake_delta_wall_ms > 2500`), or when elapsed unbiased time is `< threshold_ms`.
#[inline]
pub fn evaluate_hang_state(
    busy_since_ms: u64,
    now_ms: u64,
    modal_paused: bool,
    wake_delta_wall_ms: u64,
    threshold_ms: u64,
) -> bool {
    if busy_since_ms == 0 || modal_paused || wake_delta_wall_ms > WATCHDOG_SLEEP_JUMP_MS {
        return false;
    }
    now_ms.saturating_sub(busy_since_ms) >= threshold_ms
}

/// Snapshot of captured UI thread instruction/stack pointers (best-effort on x86_64 Windows).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiThreadContextSnapshot {
    pub rip: usize,
    pub rsp: usize,
    pub module_rva: String,
}

/// Formats a structured hang diagnostic report suitable for `hang_latest.log` and `amlight.log`.
pub fn format_hang_report(
    ui_tid: u32,
    hung_ms: u64,
    stage: UiStage,
    last_msg: u32,
    last_action: &str,
    held_locks: &[HeldLockInfo],
    ctx: Option<&UiThreadContextSnapshot>,
) -> String {
    let action_desc = if last_action.is_empty() {
        "<none>"
    } else {
        last_action
    };
    let mut out = format!(
        "================ AM LIGHT UI HANG DIAGNOSTIC ================\r\n\
         Time        : {}\r\n\
         Version     : v{}\r\n\
         PID / UI TID: {} / {}\r\n\
         Hung For    : {} ms\r\n\
         UI Stage    : {}\r\n\
         Last Msg    : 0x{:04X}\r\n\
         Last Action : {}\r\n",
        crate::logger::format_local_timestamp(),
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        ui_tid,
        hung_ms,
        stage.as_str(),
        last_msg,
        action_desc
    );

    if let Some(c) = ctx {
        let loc = if c.module_rva.is_empty() {
            format!("0x{:016X}", c.rip)
        } else {
            c.module_rva.clone()
        };
        out.push_str(&format!(
            "UI Context  : {} (RIP=0x{:016X}, RSP=0x{:016X})\r\n",
            loc, c.rip, c.rsp
        ));
    } else {
        out.push_str("UI Context  : <unavailable>\r\n");
    }

    if held_locks.is_empty() {
        out.push_str("Held Locks  : <none tracked>\r\n");
    } else {
        out.push_str("Held Locks  :\r\n");
        for lock in held_locks {
            out.push_str(&format!(
                "  - [{}] holder_tid={} held_at={} held_ms={}ms\r\n",
                lock.name, lock.holder_tid, lock.held_at, lock.held_ms
            ));
        }
    }
    out.push_str("=============================================================\r\n");
    out
}

#[cfg(target_os = "windows")]
fn format_hang_dialog_text(
    hung_ms: u64,
    stage: UiStage,
    last_msg: u32,
    last_action: &str,
    held_locks: &[HeldLockInfo],
    log_path: Option<&std::path::Path>,
) -> String {
    let secs = (hung_ms as f64) / 1000.0;
    let action_line = if last_action.is_empty() {
        String::new()
    } else {
        format!("\n最近操作：{last_action}")
    };
    let locks_summary = if held_locks.is_empty() {
        "未检测到受管锁占用（可能为系统接口或图形驱动阻塞）".to_string()
    } else {
        let mut lines = Vec::with_capacity(held_locks.len().min(4));
        for l in held_locks.iter().take(4) {
            lines.push(format!(
                "• {}（线程 {} @ {}，已持有 {}ms）",
                l.name, l.holder_tid, l.held_at, l.held_ms
            ));
        }
        lines.join("\n")
    };
    let path_str = log_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "%APPDATA%\\AMLight\\logs\\hang_latest.log".to_string());

    format!(
        "检测到 AM Light 主界面已无响应约 {secs:.1} 秒。\n\n\
         阻塞阶段：{stage}（消息 0x{last_msg:04X}）{action_line}\n\
         持锁诊断：\n{locks_summary}\n\n\
         完整诊断报告已写入：\n{path_str}\n\n\
         请选择处理方式：\n\
         • 中止 (Abort)：刷盘日志并立即安全退出\n\
         • 重试 (Retry)：继续等待 10 秒\n\
         • 忽略 (Ignore)：本次卡顿不再提示并打开日志目录"
    )
}

#[cfg(target_os = "windows")]
fn confirm_window_hung(hwnd_raw: isize) -> bool {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_NULL,
    };

    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let mut probe_result: usize = 0;
    let res = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            WATCHDOG_PROBE_TIMEOUT_MS,
            Some(&mut probe_result),
        )
    };
    // `SendMessageTimeoutW` returns `0` when the window timed out or failed to respond.
    res.0 == 0
}

#[cfg(target_os = "windows")]
fn resolve_module_rva(addr: usize) -> String {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };

    if addr == 0 {
        return "0x0000000000000000".to_string();
    }
    unsafe {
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
            return format!("{base_name}+0x{rva:X}");
        }
    }
    format!("0x{addr:016X}")
}

/// Best-effort captures the UI thread's `RIP/RSP` and module+RVA.
/// Guarantees `ResumeThread` and `CloseHandle` via RAII guards, and performs zero heap allocations
/// or loader calls while the UI thread is suspended to avoid heap/loader-lock deadlocks.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn capture_ui_thread_context(ui_tid: u32) -> Option<UiThreadContextSnapshot> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::Debug::{
        GetThreadContext, CONTEXT, CONTEXT_CONTROL_AMD64,
    };
    use windows::Win32::System::Threading::{
        OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
    };

    if ui_tid == 0 || ui_tid == sync_guard::current_tid() {
        return None;
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct ResumeGuard(HANDLE);
    impl Drop for ResumeGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = ResumeThread(self.0);
            }
        }
    }

    #[repr(C, align(16))]
    struct AlignedContext(CONTEXT);

    let handle =
        unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT, false, ui_tid) }.ok()?;
    let _handle_guard = HandleGuard(handle);

    let captured_regs: Option<(usize, usize)> = unsafe {
        let prev_suspend = SuspendThread(handle);
        if prev_suspend == u32::MAX {
            None
        } else {
            let _resume_guard = ResumeGuard(handle);
            let mut ctx: AlignedContext = std::mem::zeroed();
            ctx.0.ContextFlags = CONTEXT_CONTROL_AMD64;
            if GetThreadContext(handle, &mut ctx.0).is_ok() {
                Some((ctx.0.Rip as usize, ctx.0.Rsp as usize))
            } else {
                None
            }
            // `_resume_guard` drops right here BEFORE any heap allocation or loader call!
        }
    };

    let (rip, rsp) = captured_regs?;
    let module_rva = resolve_module_rva(rip);
    Some(UiThreadContextSnapshot {
        rip,
        rsp,
        module_rva,
    })
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn capture_ui_thread_context(_ui_tid: u32) -> Option<UiThreadContextSnapshot> {
    None
}

#[cfg(target_os = "windows")]
enum HangDialogChoice {
    Abort,
    Retry,
    Ignore,
}

#[cfg(target_os = "windows")]
fn show_hang_dialog(
    hung_ms: u64,
    stage: UiStage,
    last_msg: u32,
    last_action: &str,
    held_locks: &[HeldLockInfo],
    log_path: Option<&std::path::Path>,
) -> HangDialogChoice {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDABORT, IDIGNORE, IDRETRY, MB_ABORTRETRYIGNORE, MB_ICONERROR,
        MB_SETFOREGROUND, MB_TOPMOST,
    };

    let title = HSTRING::from("AM Light 界面无响应诊断");
    let body = HSTRING::from(format_hang_dialog_text(
        hung_ms,
        stage,
        last_msg,
        last_action,
        held_locks,
        log_path,
    ));

    // Non-parented (`None` == `HWND(0)`) top-most dialog so it never blocks on the hung HWND.
    let res = unsafe {
        MessageBoxW(
            None,
            &body,
            &title,
            MB_ABORTRETRYIGNORE | MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    if res == IDABORT {
        HangDialogChoice::Abort
    } else if res == IDIGNORE {
        HangDialogChoice::Ignore
    } else if res == IDRETRY {
        HangDialogChoice::Retry
    } else {
        HangDialogChoice::Retry
    }
}

fn watchdog_loop(hwnd: isize, ui_tid: u32, exited: Arc<(Mutex<bool>, Condvar)>) {
    let _exit_guard = WatchdogExitGuard { exited };
    let wake = watchdog_wake();
    let poll_dur = Duration::from_millis(WATCHDOG_POLL_INTERVAL_MS);
    let mut suppressed_busy_since: u64 = 0;
    let mut cooldown_until_ms: u64 = 0;

    loop {
        if WATCHDOG_SHUTDOWN.load(Ordering::Acquire) {
            break;
        }

        let mono_before = Instant::now();
        let wall_before = SystemTime::now();
        {
            let guard = wake
                .lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard || WATCHDOG_SHUTDOWN.load(Ordering::Acquire) {
                break;
            }
            let _ = wake.cvar.wait_timeout(guard, poll_dur);
        }

        if WATCHDOG_SHUTDOWN.load(Ordering::Acquire) {
            break;
        }

        let mono_delta_ms = mono_before.elapsed().as_millis() as u64;
        let wall_delta_ms = wall_before
            .elapsed()
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let wake_delta_wall_ms = mono_delta_ms.max(wall_delta_ms);

        let busy_since = UI_BUSY_SINCE_MS.load(Ordering::Acquire);
        if busy_since == 0 {
            suppressed_busy_since = 0;
            cooldown_until_ms = 0;
            continue;
        }

        let now_ms = sync_guard::unbiased_now_ms();
        if wake_delta_wall_ms > WATCHDOG_SLEEP_JUMP_MS {
            // OS sleep/hibernate or debugger pause detected: grant a fresh grace period.
            cooldown_until_ms = now_ms.saturating_add(WATCHDOG_HANG_THRESHOLD_MS);
            continue;
        }

        let modal_paused = is_modal_paused();
        if modal_paused {
            continue;
        }
        if suppressed_busy_since == busy_since || now_ms < cooldown_until_ms {
            continue;
        }

        if !evaluate_hang_state(
            busy_since,
            now_ms,
            modal_paused,
            wake_delta_wall_ms,
            WATCHDOG_HANG_THRESHOLD_MS,
        ) {
            continue;
        }

        #[cfg(target_os = "windows")]
        {
            if !confirm_window_hung(hwnd) {
                continue;
            }
            if WATCHDOG_SHUTDOWN.load(Ordering::Acquire) {
                break;
            }
            if is_modal_paused() {
                continue;
            }
            let current_busy = UI_BUSY_SINCE_MS.load(Ordering::Acquire);
            if current_busy == 0 || current_busy != busy_since {
                continue;
            }

            let stage = current_ui_stage();
            let last_msg = UI_LAST_MSG.load(Ordering::Acquire);
            let last_action = last_ui_action();
            let held_locks = sync_guard::snapshot_held_locks();
            let total_hung_ms = sync_guard::unbiased_now_ms().saturating_sub(busy_since);
            let ui_ctx = capture_ui_thread_context(ui_tid);

            let report = format_hang_report(
                ui_tid,
                total_hung_ms,
                stage,
                last_msg,
                last_action,
                &held_locks,
                ui_ctx.as_ref(),
            );
            let log_path = crate::logger::write_hang_report(&report);

            let choice = show_hang_dialog(
                total_hung_ms,
                stage,
                last_msg,
                last_action,
                &held_locks,
                log_path.as_deref(),
            );
            if WATCHDOG_SHUTDOWN.load(Ordering::Acquire) {
                break;
            }
            match choice {
                HangDialogChoice::Abort => {
                    crate::logger::try_flush_nonblocking(true);
                    unsafe {
                        windows::Win32::System::Threading::ExitProcess(WATCHDOG_ABORT_EXIT_CODE);
                    }
                }
                HangDialogChoice::Retry => {
                    cooldown_until_ms =
                        sync_guard::unbiased_now_ms().saturating_add(WATCHDOG_RETRY_COOLDOWN_MS);
                }
                HangDialogChoice::Ignore => {
                    suppressed_busy_since = busy_since;
                    let _ = crate::logger::open_logs_folder();
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = (hwnd, ui_tid);
        }
    }
}

/// Starts the dedicated `am-ui-watchdog` OS thread (idempotent; skips when `hwnd == 0` such as
/// in windowless unit tests).
pub fn start_ui_watchdog(hwnd: isize, ui_tid: u32) {
    if hwnd == 0 {
        return;
    }
    let mut slot = watchdog_thread_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if WATCHDOG_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    WATCHDOG_SHUTDOWN.store(false, Ordering::Release);
    {
        let mut stop_flag = watchdog_wake()
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *stop_flag = false;
    }

    let exited = Arc::new((Mutex::new(false), Condvar::new()));
    let exited_bg = Arc::clone(&exited);
    match std::thread::Builder::new()
        .name("am-ui-watchdog".to_string())
        .spawn(move || watchdog_loop(hwnd, ui_tid, exited_bg))
    {
        Ok(handle) => {
            *slot = Some(WatchdogThreadState { handle, exited });
        }
        Err(_) => {
            WATCHDOG_RUNNING.store(false, Ordering::Release);
        }
    }
}

/// Signals `am-ui-watchdog` to exit promptly and clears busy/modal state. Waits at most
/// `WATCHDOG_STOP_JOIN_TIMEOUT_MS` (150ms) for a clean exit before detaching the thread handle so
/// `WM_DESTROY` never deadlocks against `MessageBoxW` or `SendMessageTimeoutW`.
pub fn stop_ui_watchdog() {
    WATCHDOG_SHUTDOWN.store(true, Ordering::Release);
    UI_BUSY_SINCE_MS.store(0, Ordering::Release);
    UI_STAGE.store(UiStage::Idle as u32, Ordering::Release);
    UI_BUSY_DEPTH.store(0, Ordering::Release);
    clear_stuck_modal_flags_on_cancel_mode();

    {
        let mut stop_flag = watchdog_wake()
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *stop_flag = true;
        watchdog_wake().cvar.notify_all();
    }

    let state = watchdog_thread_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(WatchdogThreadState { handle, exited }) = state {
        if handle.thread().id() != std::thread::current().id() {
            if wait_for_exit_signal(&exited, Duration::from_millis(WATCHDOG_STOP_JOIN_TIMEOUT_MS)) {
                let _ = handle.join();
            } else {
                crate::logger::warn(
                    "watchdog",
                    "am-ui-watchdog did not exit within 150ms during shutdown; detaching handle",
                );
                drop(handle);
            }
        }
    }
}

/// Returns `true` when the background `am-ui-watchdog` thread is active.
pub fn is_watchdog_running() -> bool {
    WATCHDOG_RUNNING.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_watchdog_globals_for_test() {
        UI_BUSY_SINCE_MS.store(0, Ordering::Release);
        UI_STAGE.store(UiStage::Idle as u32, Ordering::Release);
        UI_LAST_MSG.store(0, Ordering::Release);
        UI_BUSY_DEPTH.store(0, Ordering::Release);
        UI_MODAL_DEPTH.store(0, Ordering::Release);
        UI_MODAL_SIZEMOVE.store(false, Ordering::Release);
        UI_MODAL_MENU.store(false, Ordering::Release);
        record_ui_action("");
    }

    #[test]
    fn evaluate_hang_state_enforces_idle_modal_sleep_and_threshold_guards() {
        // Idle (`busy_since == 0`) must NEVER trigger.
        assert!(!evaluate_hang_state(0, 100_000, false, 1000, 3500));

        // Modal-paused (sizemove/menu/dialog) must NEVER trigger.
        assert!(!evaluate_hang_state(1000, 50_000, true, 1000, 3500));

        // Sleep/hibernate wall-clock jump (> 2500ms) must NEVER trigger.
        assert!(!evaluate_hang_state(1000, 50_000, false, 2501, 3500));
        assert!(!evaluate_hang_state(1000, 50_000, false, 60_000, 3500));

        // Below threshold must NOT trigger; at/above threshold MUST trigger.
        assert!(!evaluate_hang_state(1000, 4499, false, 1000, 3500));
        assert!(evaluate_hang_state(1000, 4500, false, 1000, 3500));
        assert!(evaluate_hang_state(1000, 6000, false, 2500, 3500));

        // Clock inversion safety (`now < busy_since`).
        assert!(!evaluate_hang_state(5000, 4000, false, 1000, 3500));
    }

    #[test]
    fn modal_pause_guards_and_unbalanced_win32_flags_never_underflow() {
        reset_watchdog_globals_for_test();
        assert!(!is_modal_paused());

        // Unbalanced Win32 exit flags must not underflow or corrupt state.
        set_modal_sizemove(false);
        set_modal_menu(false);
        assert!(!is_modal_paused());

        set_modal_sizemove(true);
        assert!(is_modal_paused());
        clear_stuck_modal_flags_on_cancel_mode();
        assert!(!is_modal_paused());

        set_modal_menu(true);
        assert!(is_modal_paused());

        // Scoped RAII modal pause remains active even if WM_CANCELMODE clears loop flags.
        {
            let _m1 = enter_modal_pause();
            let _m2 = enter_modal_pause();
            clear_stuck_modal_flags_on_cancel_mode();
            assert!(is_modal_paused());
            assert_eq!(current_ui_busy_since_ms(), 0);
        }
        assert!(!is_modal_paused());
    }

    #[test]
    fn nested_ui_busy_guards_preserve_outer_timestamp_and_restore_stage() {
        reset_watchdog_globals_for_test();
        record_ui_action("UiAction::NextTrack");
        assert_eq!(last_ui_action(), "UiAction::NextTrack");

        let outer = begin_ui_busy(UiStage::WndProc, 0x0202);
        let t_outer = current_ui_busy_since_ms();
        assert!(t_outer >= 1);
        assert_eq!(current_ui_stage(), UiStage::WndProc);

        std::thread::sleep(Duration::from_millis(5));
        {
            let _inner = begin_ui_busy(UiStage::Action, 0);
            assert_eq!(current_ui_stage(), UiStage::Action);
            assert_eq!(
                current_ui_busy_since_ms(),
                t_outer,
                "nested begin_ui_busy must preserve outer start timestamp"
            );
            assert_eq!(UI_LAST_MSG.load(Ordering::Acquire), 0x0202);
        }

        // Inner drop restores outer stage without clearing busy timestamp.
        assert_eq!(current_ui_stage(), UiStage::WndProc);
        assert_eq!(current_ui_busy_since_ms(), t_outer);

        outer.finish();
        assert_eq!(current_ui_stage(), UiStage::Idle);
        assert_eq!(current_ui_busy_since_ms(), 0);
    }

    #[test]
    fn transient_stall_predicate_and_report_formatting_work_cleanly() {
        assert_eq!(evaluate_transient_stall(0, 5000, false), None);
        assert_eq!(evaluate_transient_stall(1000, 2999, false), None);
        assert_eq!(evaluate_transient_stall(1000, 3000, true), None);
        assert_eq!(evaluate_transient_stall(1000, 3000, false), Some(2000));

        let locks = vec![HeldLockInfo {
            name: "native_player::PLAYER",
            holder_tid: 4321,
            held_at: "native_player::control",
            held_ms: 5120,
        }];
        let ctx = UiThreadContextSnapshot {
            rip: 0x0000_7FF7_1234_5678,
            rsp: 0x0000_00AB_CDEF_0000,
            module_rva: "AM-Light.exe+0x12345".to_string(),
        };
        let report = format_hang_report(
            1111,
            5200,
            UiStage::Action,
            0x0202,
            "UiAction::ControlNext",
            &locks,
            Some(&ctx),
        );
        assert!(report.contains("AM LIGHT UI HANG DIAGNOSTIC"));
        assert!(report.contains("UI Stage    : Action"));
        assert!(report.contains("Last Msg    : 0x0202"));
        assert!(report.contains("Last Action : UiAction::ControlNext"));
        assert!(report.contains("native_player::PLAYER"));
        assert!(report.contains("holder_tid=4321"));
        assert!(report.contains("AM-Light.exe+0x12345"));
    }

    #[test]
    fn start_ui_watchdog_skips_when_hwnd_is_zero() {
        start_ui_watchdog(0, 0);
        assert!(!is_watchdog_running());
        stop_ui_watchdog();
        assert!(!is_watchdog_running());
    }

    #[test]
    fn stop_ui_watchdog_exits_fast_normally_and_detaches_when_blocked() {
        reset_watchdog_globals_for_test();
        stop_ui_watchdog();
        assert!(!is_watchdog_running());

        // 1. Normal lifecycle: fast clean exit well under 150ms.
        start_ui_watchdog(1, sync_guard::current_tid());
        assert!(is_watchdog_running());
        let t0 = Instant::now();
        stop_ui_watchdog();
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "normal stop_ui_watchdog should exit promptly, took {:?}",
            t0.elapsed()
        );
        assert!(!is_watchdog_running());

        // 2. Blocked watchdog thread (simulating MessageBoxW / SendMessageTimeoutW):
        // stop_ui_watchdog must return within ~150ms without deadlocking, keep
        // is_watchdog_running() == true until the detached thread exits, and flip to false once
        // the detached thread completes.
        let (unblock_tx, unblock_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let exited = Arc::new((Mutex::new(false), Condvar::new()));
        let exited_bg = Arc::clone(&exited);
        WATCHDOG_RUNNING.store(true, Ordering::Release);
        let handle = std::thread::Builder::new()
            .name("am-ui-watchdog-test-blocked".to_string())
            .spawn(move || {
                let _guard = WatchdogExitGuard { exited: exited_bg };
                let _ = unblock_rx.recv();
            })
            .expect("spawn simulated blocked watchdog");
        {
            let mut slot = watchdog_thread_slot()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *slot = Some(WatchdogThreadState {
                handle,
                exited: Arc::clone(&exited),
            });
        }

        let t1 = Instant::now();
        stop_ui_watchdog();
        let stop_elapsed = t1.elapsed();
        assert!(
            stop_elapsed < Duration::from_millis(600),
            "stop_ui_watchdog must bound wait to ~150ms and detach when blocked, took {stop_elapsed:?}"
        );
        assert!(
            is_watchdog_running(),
            "is_watchdog_running() must stay true while the detached watchdog thread is still blocked"
        );

        let _ = unblock_tx.send(());
        assert!(
            wait_for_exit_signal(&exited, Duration::from_secs(2)),
            "detached watchdog thread must signal exit once unblocked"
        );
        assert!(
            !is_watchdog_running(),
            "is_watchdog_running() must become false once the detached thread exits"
        );
    }
}
