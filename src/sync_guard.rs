use std::backtrace::Backtrace;
use std::collections::VecDeque;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

/// Maximum number of `TrackedMutex` instances tracked in the lock-free global diagnostic registry.
pub const MAX_TRACKED_LOCKS: usize = 32;

const MAX_FAULT_BANNERS: usize = 8;
const RECOVER_DEFAULT_TIMEOUT: Duration = Duration::from_millis(1500);
const SEQLOCK_MAX_RETRIES: usize = 32;

/// Structured fault returned by `TrackedMutex` operations instead of deadlocking or silently
/// swallowing poisoned locks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockFault {
    Reentrant {
        lock: &'static str,
        held_at: &'static str,
        attempted_at: &'static str,
    },
    Timeout {
        lock: &'static str,
        holder_tid: u32,
        held_at: &'static str,
        attempted_at: &'static str,
        held_ms: u64,
        waited_ms: u64,
    },
    Poisoned {
        lock: &'static str,
        attempted_at: &'static str,
    },
}

impl fmt::Display for LockFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockFault::Reentrant {
                lock,
                held_at,
                attempted_at,
            } => write!(
                f,
                "检测到锁重入死锁保护 [{lock}]（持有点: {held_at} -> 重入点: {attempted_at}），已自动拦截避免卡死"
            ),
            LockFault::Timeout {
                lock,
                holder_tid,
                held_at,
                attempted_at,
                held_ms,
                waited_ms,
            } => write!(
                f,
                "等待锁超时 [{lock}]（持锁线程 {holder_tid} @ {held_at}，已持有 {held_ms}ms，等待 {waited_ms}ms，请求点: {attempted_at}），已自动报错兜底"
            ),
            LockFault::Poisoned { lock, attempted_at } => write!(
                f,
                "锁状态已损坏 [{lock}]（请求点: {attempted_at}），已自动拦截避免卡死"
            ),
        }
    }
}

impl std::error::Error for LockFault {}

impl From<LockFault> for String {
    fn from(fault: LockFault) -> Self {
        fault.to_string()
    }
}

/// Diagnostic snapshot of a currently held `TrackedMutex` captured lock-free by the watchdog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldLockInfo {
    pub name: &'static str,
    pub holder_tid: u32,
    pub held_at: &'static str,
    pub held_ms: u64,
}

fn monotonic_fallback_now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    // Offset by +1 so `0` always remains a reserved "unset / idle" sentinel.
    (start.elapsed().as_millis() as u64).saturating_add(1)
}

/// Returns a monotonic timestamp in milliseconds that excludes OS sleep/hibernate time on Windows
/// (`QueryUnbiasedInterruptTime`), falling back to monotonic `Instant` on non-Windows targets.
/// Always returns `>= 1` so `0` remains a safe "unset / idle" sentinel.
#[cfg(target_os = "windows")]
pub fn unbiased_now_ms() -> u64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryUnbiasedInterruptTime(unbiased_time: *mut u64) -> i32;
    }
    let mut ticks_100ns: u64 = 0;
    let ok = unsafe { QueryUnbiasedInterruptTime(&mut ticks_100ns) };
    if ok != 0 {
        (ticks_100ns / 10_000).max(1)
    } else {
        monotonic_fallback_now_ms()
    }
}

/// Returns a monotonic timestamp in milliseconds (`>= 1`).
#[cfg(not(target_os = "windows"))]
pub fn unbiased_now_ms() -> u64 {
    monotonic_fallback_now_ms()
}

/// Returns the current OS thread ID (`>= 1`, never `0`).
#[cfg(target_os = "windows")]
#[inline]
pub fn current_tid() -> u32 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    unsafe { GetCurrentThreadId() }.max(1)
}

/// Returns a stable unique per-thread ID (`>= 1`, never `0`) on non-Windows targets.
#[cfg(not(target_os = "windows"))]
#[inline]
pub fn current_tid() -> u32 {
    static NEXT_TID: AtomicU32 = AtomicU32::new(1);
    thread_local! {
        static LOCAL_TID: u32 = {
            loop {
                let id = NEXT_TID.fetch_add(1, Ordering::Relaxed);
                if id != 0 {
                    return id;
                }
            }
        };
    }
    LOCAL_TID.with(|id| *id)
}

/// Reconstructs a `&'static str` from a `(ptr, len)` pair originally extracted from a `&'static str`.
///
/// # Safety
/// `(ptr, len)` must have been obtained from the exact same `&'static str` value via a consistent
/// seqlock snapshot (guaranteed by even matching sequence numbers).
#[inline]
unsafe fn static_str_from_parts(ptr: usize, len: usize) -> &'static str {
    if ptr == 0 {
        return "";
    }
    let bytes = std::slice::from_raw_parts(ptr as *const u8, len);
    std::str::from_utf8_unchecked(bytes)
}

/// Lock-free atomic storage for a `&'static str` using a bounded-retry atomic seqlock so readers
/// never observe torn `(ptr, len)` pairs and never block.
pub(crate) struct AtomicStaticStr {
    seq: AtomicU64,
    ptr: AtomicUsize,
    len: AtomicUsize,
}

impl AtomicStaticStr {
    pub(crate) const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            ptr: AtomicUsize::new(0),
            len: AtomicUsize::new(0),
        }
    }

    pub(crate) fn store(&self, s: &'static str) {
        let p = if s.is_empty() { 0 } else { s.as_ptr() as usize };
        let l = s.len();
        // Serialize concurrent stores via CAS on even `seq` -> `seq + 1` (odd).
        let mut s_val = self.seq.load(Ordering::Relaxed);
        loop {
            if s_val & 1 != 0 {
                std::hint::spin_loop();
                s_val = self.seq.load(Ordering::Relaxed);
                continue;
            }
            match self.seq.compare_exchange_weak(
                s_val,
                s_val.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(cur) => s_val = cur,
            }
        }
        fence(Ordering::Release);
        self.ptr.store(p, Ordering::Relaxed);
        self.len.store(l, Ordering::Relaxed);
        self.seq.store(s_val.wrapping_add(2), Ordering::Release);
    }

    pub(crate) fn load(&self) -> &'static str {
        for _ in 0..SEQLOCK_MAX_RETRIES {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let p = self.ptr.load(Ordering::Relaxed);
            let l = self.len.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Relaxed);
            if s1 == s2 {
                // SAFETY: `(p, l)` came from a single quiescent `store(&'static str)` snapshot.
                return unsafe { static_str_from_parts(p, l) };
            }
        }
        ""
    }
}

/// Static-lifetime metadata slot for one `TrackedMutex`. Never freed, eliminating any
/// use-after-free hazard when `snapshot_held_locks()` runs concurrently with `TrackedMutex::drop`.
struct LockMetaSlot {
    in_use: AtomicBool,
    seq: AtomicU64,
    name_ptr: AtomicUsize,
    name_len: AtomicUsize,
    owner_tid: AtomicU32,
    site_ptr: AtomicUsize,
    site_len: AtomicUsize,
    acquired_at_ms: AtomicU64,
}

impl LockMetaSlot {
    const fn new() -> Self {
        Self {
            in_use: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            name_ptr: AtomicUsize::new(0),
            name_len: AtomicUsize::new(0),
            owner_tid: AtomicU32::new(0),
            site_ptr: AtomicUsize::new(0),
            site_len: AtomicUsize::new(0),
            acquired_at_ms: AtomicU64::new(0),
        }
    }

    /// Single-writer seqlock update (callers are strictly serialized by slot ownership / mutex).
    #[inline]
    fn write_locked(&self, f: impl FnOnce(&Self)) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        f(self);
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    fn init_name(&self, name: &'static str) {
        let p = if name.is_empty() {
            0
        } else {
            name.as_ptr() as usize
        };
        let l = name.len();
        self.write_locked(|slot| {
            slot.name_ptr.store(p, Ordering::Relaxed);
            slot.name_len.store(l, Ordering::Relaxed);
            slot.owner_tid.store(0, Ordering::Relaxed);
            slot.site_ptr.store(0, Ordering::Relaxed);
            slot.site_len.store(0, Ordering::Relaxed);
            slot.acquired_at_ms.store(0, Ordering::Relaxed);
        });
    }

    fn clear_all(&self) {
        self.write_locked(|slot| {
            slot.name_ptr.store(0, Ordering::Relaxed);
            slot.name_len.store(0, Ordering::Relaxed);
            slot.owner_tid.store(0, Ordering::Relaxed);
            slot.site_ptr.store(0, Ordering::Relaxed);
            slot.site_len.store(0, Ordering::Relaxed);
            slot.acquired_at_ms.store(0, Ordering::Relaxed);
        });
    }

    #[inline]
    fn record_acquire(&self, tid: u32, site: &'static str, now_ms: u64) {
        let p = if site.is_empty() {
            0
        } else {
            site.as_ptr() as usize
        };
        let l = site.len();
        self.write_locked(|slot| {
            slot.owner_tid.store(tid, Ordering::Relaxed);
            slot.site_ptr.store(p, Ordering::Relaxed);
            slot.site_len.store(l, Ordering::Relaxed);
            slot.acquired_at_ms.store(now_ms, Ordering::Relaxed);
        });
    }

    #[inline]
    fn record_release(&self) {
        self.write_locked(|slot| {
            slot.owner_tid.store(0, Ordering::Relaxed);
            slot.site_ptr.store(0, Ordering::Relaxed);
            slot.site_len.store(0, Ordering::Relaxed);
            slot.acquired_at_ms.store(0, Ordering::Relaxed);
        });
    }

    #[inline]
    fn owner_tid_fast(&self) -> u32 {
        self.owner_tid.load(Ordering::Acquire)
    }

    /// Reads a consistent snapshot of `(name, owner_tid, held_at, acquired_at_ms)` lock-free.
    fn snapshot(&self) -> Option<(&'static str, u32, &'static str, u64)> {
        for _ in 0..SEQLOCK_MAX_RETRIES {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let n_ptr = self.name_ptr.load(Ordering::Relaxed);
            let n_len = self.name_len.load(Ordering::Relaxed);
            let tid = self.owner_tid.load(Ordering::Relaxed);
            let s_ptr = self.site_ptr.load(Ordering::Relaxed);
            let s_len = self.site_len.load(Ordering::Relaxed);
            let acq = self.acquired_at_ms.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Relaxed);
            if s1 == s2 {
                // SAFETY: All `(ptr, len)` pairs belong to `'static` `&str` values written in a
                // single quiescent seqlock version.
                let name = unsafe { static_str_from_parts(n_ptr, n_len) };
                let site = unsafe { static_str_from_parts(s_ptr, s_len) };
                return Some((name, tid, site, acq));
            }
        }
        None
    }
}

static LOCK_REGISTRY: [LockMetaSlot; MAX_TRACKED_LOCKS] = {
    const INIT: LockMetaSlot = LockMetaSlot::new();
    [INIT; MAX_TRACKED_LOCKS]
};

fn allocate_registry_slot(name: &'static str) -> Option<usize> {
    for (idx, slot) in LOCK_REGISTRY.iter().enumerate() {
        if slot
            .in_use
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            slot.init_name(name);
            return Some(idx);
        }
    }
    None
}

fn release_registry_slot(idx: usize) {
    if let Some(slot) = LOCK_REGISTRY.get(idx) {
        slot.clear_all();
        slot.in_use.store(false, Ordering::Release);
    }
}

/// Captures a lock-free snapshot of every currently held `TrackedMutex` registered in the global
/// static table. Safe to invoke from the watchdog thread even while other threads are deadlocked.
pub fn snapshot_held_locks() -> Vec<HeldLockInfo> {
    let now = unbiased_now_ms();
    let mut held = Vec::new();
    for slot in &LOCK_REGISTRY {
        if !slot.in_use.load(Ordering::Acquire) {
            continue;
        }
        if slot.owner_tid_fast() == 0 {
            continue;
        }
        if let Some((name, holder_tid, held_at, acquired_at_ms)) = slot.snapshot() {
            if holder_tid != 0 && !name.is_empty() {
                let held_ms = if acquired_at_ms != 0 {
                    now.saturating_sub(acquired_at_ms)
                } else {
                    0
                };
                held.push(HeldLockInfo {
                    name,
                    holder_tid,
                    held_at: if held_at.is_empty() {
                        "<unknown>"
                    } else {
                        held_at
                    },
                    held_ms,
                });
            }
        }
    }
    held
}

/// Returns the number of currently occupied slots in the global lock registry.
pub fn registered_lock_count() -> usize {
    LOCK_REGISTRY
        .iter()
        .filter(|slot| slot.in_use.load(Ordering::Acquire))
        .count()
}

static FAULT_BANNERS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn fault_banner_queue() -> &'static Mutex<VecDeque<String>> {
    FAULT_BANNERS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_FAULT_BANNERS)))
}

/// Formats the canonical poison-recovery fault banner matched verbatim by `i18n.rs`
/// across all 5 locales (`zh-CN`, `zh-TW`, `en`, `ja`, `ko`).
pub fn format_poison_recovered_banner(lock: &'static str, site: &'static str) -> String {
    format!("锁状态已损坏并自动恢复 [{lock}]（请求点: {site}），已执行兜底清理")
}

/// Enqueues a one-shot lock-fault banner message for the UI to surface. Always uses `try_lock`
/// with a bounded capacity of 8 entries so it can NEVER deadlock or block any caller.
pub fn push_lock_fault_banner(msg: String) {
    if msg.trim().is_empty() {
        return;
    }
    let mut guard = match fault_banner_queue().try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if guard.back().map(|s| s.as_str()) == Some(msg.as_str()) {
        return;
    }
    while guard.len() >= MAX_FAULT_BANNERS {
        guard.pop_front();
    }
    guard.push_back(msg);
}

/// Pops the oldest pending lock-fault banner message, if any. Always uses `try_lock` so it is
/// strictly non-blocking on the UI thread.
pub fn take_lock_fault_banner() -> Option<String> {
    let mut guard = match fault_banner_queue().try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    guard.pop_front()
}

enum MetaBinding {
    Registered(usize),
    Unregistered(LockMetaSlot),
}

struct WaiterCountGuard<'a> {
    waiters: &'a AtomicUsize,
}

impl<'a> WaiterCountGuard<'a> {
    fn enter(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self { waiters }
    }
}

impl Drop for WaiterCountGuard<'_> {
    fn drop(&mut self) {
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Mutex wrapper providing O(1) same-thread re-entrancy interception, bounded `Condvar` timeouts,
/// explicit poison diagnostics, and lock-free holder inspection for the UI freeze watchdog.
pub struct TrackedMutex<T> {
    name: &'static str,
    inner: Mutex<T>,
    wait_lock: Mutex<()>,
    wait_cvar: Condvar,
    waiters: AtomicUsize,
    meta: MetaBinding,
}

impl<T> TrackedMutex<T> {
    pub fn new(name: &'static str, value: T) -> Self {
        let meta = match allocate_registry_slot(name) {
            Some(idx) => MetaBinding::Registered(idx),
            None => {
                let slot = LockMetaSlot::new();
                slot.in_use.store(true, Ordering::Release);
                slot.init_name(name);
                MetaBinding::Unregistered(slot)
            }
        };
        Self {
            name,
            inner: Mutex::new(value),
            wait_lock: Mutex::new(()),
            wait_cvar: Condvar::new(),
            waiters: AtomicUsize::new(0),
            meta,
        }
    }

    #[inline]
    pub fn name(&self) -> &'static str {
        self.name
    }

    #[inline]
    fn meta_slot(&self) -> &LockMetaSlot {
        match &self.meta {
            MetaBinding::Registered(idx) => &LOCK_REGISTRY[*idx],
            MetaBinding::Unregistered(slot) => slot,
        }
    }

    /// Returns `true` if the current thread currently holds this lock.
    #[inline]
    pub fn is_held_by_current_thread(&self) -> bool {
        self.meta_slot().owner_tid_fast() == current_tid()
    }

    fn check_reentrant(&self, me: u32, site: &'static str) -> Result<(), LockFault> {
        let slot = self.meta_slot();
        if slot.owner_tid_fast() == me {
            let held_at = slot
                .snapshot()
                .map(|(_, _, held_at, _)| held_at)
                .filter(|s| !s.is_empty())
                .unwrap_or("<unknown>");
            let fault = LockFault::Reentrant {
                lock: self.name,
                held_at,
                attempted_at: site,
            };
            let bt = Backtrace::force_capture();
            crate::logger::error("sync_guard", &format!("{fault}\nBacktrace:\n{bt}"));
            push_lock_fault_banner(fault.to_string());
            return Err(fault);
        }
        Ok(())
    }

    fn build_timeout_fault(&self, site: &'static str, waited_ms: u64) -> LockFault {
        let now = unbiased_now_ms();
        let (holder_tid, held_at, held_ms) = match self.meta_slot().snapshot() {
            Some((_, tid, held_at, acq)) => (
                tid,
                if held_at.is_empty() {
                    "<unknown>"
                } else {
                    held_at
                },
                if acq != 0 {
                    now.saturating_sub(acq)
                } else {
                    0
                },
            ),
            None => (0, "<unknown>", 0),
        };
        let fault = LockFault::Timeout {
            lock: self.name,
            holder_tid,
            held_at,
            attempted_at: site,
            held_ms,
            waited_ms,
        };
        crate::logger::error("sync_guard", &fault.to_string());
        push_lock_fault_banner(fault.to_string());
        fault
    }

    fn build_poisoned_fault(&self, site: &'static str) -> LockFault {
        let fault = LockFault::Poisoned {
            lock: self.name,
            attempted_at: site,
        };
        crate::logger::error("sync_guard", &fault.to_string());
        push_lock_fault_banner(fault.to_string());
        fault
    }

    #[inline]
    fn finish_acquire<'a>(
        &'a self,
        guard: MutexGuard<'a, T>,
        tid: u32,
        site: &'static str,
    ) -> TrackedGuard<'a, T> {
        self.meta_slot()
            .record_acquire(tid, site, unbiased_now_ms());
        TrackedGuard {
            mutex: self,
            guard: Some(guard),
        }
    }

    fn finish_poisoned_recovery<'a>(
        &'a self,
        guard: MutexGuard<'a, T>,
        tid: u32,
        site: &'static str,
    ) -> TrackedGuard<'a, T> {
        let msg = format_poison_recovered_banner(self.name, site);
        crate::logger::error("sync_guard", &msg);
        push_lock_fault_banner(msg);
        self.finish_acquire(guard, tid, site)
    }

    /// Acquires the lock within `timeout`, intercepting same-thread re-entrancy immediately in O(1)
    /// and surfacing structured `LockFault` diagnostics on timeout or poison.
    pub fn lock_timeout(
        &self,
        timeout: Duration,
        site: &'static str,
    ) -> Result<TrackedGuard<'_, T>, LockFault> {
        let me = current_tid();
        self.check_reentrant(me, site)?;

        // Fast path: zero condvar overhead when uncontended.
        match self.inner.try_lock() {
            Ok(guard) => return Ok(self.finish_acquire(guard, me, site)),
            Err(TryLockError::Poisoned(p)) => {
                // Drop the inner MutexGuard before logging or waking other waiters so they observe
                // `Poisoned` immediately instead of `WouldBlock`.
                drop(p);
                if self.waiters.load(Ordering::SeqCst) > 0 {
                    let _wg = self
                        .wait_lock
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    self.wait_cvar.notify_all();
                }
                return Err(self.build_poisoned_fault(site));
            }
            Err(TryLockError::WouldBlock) => {}
        }

        if timeout.is_zero() {
            return Err(self.build_timeout_fault(site, 0));
        }

        let started = Instant::now();
        let deadline = started + timeout;
        let _waiter_guard = WaiterCountGuard::enter(&self.waiters);

        let mut wg = self
            .wait_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match self.inner.try_lock() {
                Ok(guard) => {
                    drop(wg);
                    return Ok(self.finish_acquire(guard, me, site));
                }
                Err(TryLockError::Poisoned(p)) => {
                    // Explicitly drop the inner MutexGuard BEFORE notifying and releasing `wg` so
                    // woken waiters observe `Poisoned` immediately instead of `WouldBlock`.
                    drop(p);
                    self.wait_cvar.notify_all();
                    drop(wg);
                    return Err(self.build_poisoned_fault(site));
                }
                Err(TryLockError::WouldBlock) => {}
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(wg);
                let waited_ms = started.elapsed().as_millis() as u64;
                return Err(self.build_timeout_fault(site, waited_ms));
            }

            let (next_wg, _wait_res) = self
                .wait_cvar
                .wait_timeout(wg, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            wg = next_wg;
        }
    }

    /// Strictly non-blocking acquisition intended for the Win32 UI thread:
    /// - `Err(LockFault::Reentrant)` on same-thread re-entry
    /// - `Err(LockFault::Poisoned)` on poisoned lock
    /// - `Ok(None)` when currently held by another thread (`WouldBlock`)
    /// - `Ok(Some(guard))` when acquired immediately
    pub fn try_lock_tracked(
        &self,
        site: &'static str,
    ) -> Result<Option<TrackedGuard<'_, T>>, LockFault> {
        let me = current_tid();
        self.check_reentrant(me, site)?;

        match self.inner.try_lock() {
            Ok(guard) => Ok(Some(self.finish_acquire(guard, me, site))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Poisoned(p)) => {
                drop(p);
                Err(self.build_poisoned_fault(site))
            }
        }
    }

    /// Shutdown/cleanup acquisition path: intercepts same-thread re-entry immediately, waits up to
    /// 1500ms if contended, and on poison recovers `into_inner()`, logs an error, pushes a fault
    /// banner, and returns `Ok(guard)`.
    pub fn recover_poisoned_and_log(
        &self,
        site: &'static str,
    ) -> Result<TrackedGuard<'_, T>, LockFault> {
        self.recover_poisoned_timeout(RECOVER_DEFAULT_TIMEOUT, site)
    }

    /// Configurable-timeout variant of `recover_poisoned_and_log`.
    pub fn recover_poisoned_timeout(
        &self,
        timeout: Duration,
        site: &'static str,
    ) -> Result<TrackedGuard<'_, T>, LockFault> {
        let me = current_tid();
        self.check_reentrant(me, site)?;

        match self.inner.try_lock() {
            Ok(guard) => return Ok(self.finish_acquire(guard, me, site)),
            Err(TryLockError::Poisoned(p)) => {
                return Ok(self.finish_poisoned_recovery(p.into_inner(), me, site));
            }
            Err(TryLockError::WouldBlock) => {}
        }

        if timeout.is_zero() {
            return Err(self.build_timeout_fault(site, 0));
        }

        let started = Instant::now();
        let deadline = started + timeout;
        let _waiter_guard = WaiterCountGuard::enter(&self.waiters);

        let mut wg = self
            .wait_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match self.inner.try_lock() {
                Ok(guard) => {
                    drop(wg);
                    return Ok(self.finish_acquire(guard, me, site));
                }
                Err(TryLockError::Poisoned(p)) => {
                    drop(wg);
                    return Ok(self.finish_poisoned_recovery(p.into_inner(), me, site));
                }
                Err(TryLockError::WouldBlock) => {}
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(wg);
                let waited_ms = started.elapsed().as_millis() as u64;
                return Err(self.build_timeout_fault(site, waited_ms));
            }

            let (next_wg, _wait_res) = self
                .wait_cvar
                .wait_timeout(wg, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            wg = next_wg;
        }
    }
}

impl<T> Drop for TrackedMutex<T> {
    fn drop(&mut self) {
        if let MetaBinding::Registered(idx) = self.meta {
            release_registry_slot(idx);
        }
    }
}

/// RAII lock guard returned by `TrackedMutex`, clearing holder metadata and waking bounded waiters
/// on drop.
pub struct TrackedGuard<'a, T> {
    mutex: &'a TrackedMutex<T>,
    guard: Option<MutexGuard<'a, T>>,
}

impl<T> Deref for TrackedGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.guard
            .as_deref()
            .expect("TrackedGuard inner guard missing while active")
    }
}

impl<T> DerefMut for TrackedGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guard
            .as_deref_mut()
            .expect("TrackedGuard inner guard missing while active")
    }
}

impl<T> Drop for TrackedGuard<'_, T> {
    fn drop(&mut self) {
        // Clear holder metadata BEFORE releasing the inner mutex so any subsequent acquirer sees
        // clean state and cannot race with our metadata write.
        self.mutex.meta_slot().record_release();
        let _ = self.guard.take();
        if self.mutex.waiters.load(Ordering::SeqCst) > 0 {
            let _wg = self
                .mutex
                .wait_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if std::thread::panicking() || self.mutex.inner.is_poisoned() {
                self.mutex.wait_cvar.notify_all();
            } else {
                self.mutex.wait_cvar.notify_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn drain_banners() {
        while take_lock_fault_banner().is_some() {}
    }

    #[test]
    fn unbiased_clock_and_tid_are_nonzero_and_monotonic() {
        let t1 = unbiased_now_ms();
        std::thread::sleep(Duration::from_millis(5));
        let t2 = unbiased_now_ms();
        assert!(t1 >= 1);
        assert!(t2 >= t1);
        assert!(current_tid() >= 1);
    }

    #[test]
    fn reentrancy_is_intercepted_in_o1_without_deadlock() {
        drain_banners();
        let m = TrackedMutex::new("test::REENTRANT", 42u32);
        let _outer = m
            .lock_timeout(Duration::from_millis(200), "site::outer_hold")
            .expect("outer lock");
        assert!(m.is_held_by_current_thread());

        let err = m
            .lock_timeout(Duration::from_millis(200), "site::inner_reenter")
            .err()
            .expect("must detect reentrancy");
        assert_eq!(
            err,
            LockFault::Reentrant {
                lock: "test::REENTRANT",
                held_at: "site::outer_hold",
                attempted_at: "site::inner_reenter",
            }
        );
        let rendered = err.to_string();
        assert!(rendered.contains("test::REENTRANT"));
        assert!(rendered.contains("site::outer_hold"));
        assert!(rendered.contains("site::inner_reenter"));

        // Non-blocking try_lock_tracked must also report Reentrant on same thread.
        let try_err = m
            .try_lock_tracked("site::try_reenter")
            .err()
            .expect("try_lock_tracked must detect reentrancy");
        assert!(matches!(try_err, LockFault::Reentrant { .. }));

        // Banner queue must contain the surfaced fault.
        let banner = take_lock_fault_banner().expect("reentrant fault banner");
        assert!(banner.contains("test::REENTRANT"));
    }

    #[test]
    fn contended_timeout_reports_holder_details_and_wakes_promptly_when_released() {
        drain_banners();
        let m = Arc::new(TrackedMutex::new("test::CONTENDED", 1u32));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        let m_bg = Arc::clone(&m);
        let entered_bg = Arc::clone(&entered);
        let release_bg = Arc::clone(&release);
        let holder = std::thread::spawn(move || {
            let tid = current_tid();
            let mut g = m_bg
                .lock_timeout(Duration::from_millis(500), "worker::holding")
                .expect("worker acquire");
            *g = 99;
            entered_bg.wait();
            // Hold briefly while main thread tests try_lock_tracked, snapshot_held_locks, and timeout.
            release_bg.wait();
            drop(g);
            tid
        });

        entered.wait();

        // Non-blocking UI try_lock returns Ok(None) while another thread holds it.
        assert!(m
            .try_lock_tracked("ui::poll")
            .expect("try_lock_tracked ok")
            .is_none());

        // Lock-free registry snapshot sees the held lock.
        let snap = snapshot_held_locks();
        let entry = snap
            .iter()
            .find(|info| info.name == "test::CONTENDED")
            .expect("contended lock in snapshot");
        assert_eq!(entry.held_at, "worker::holding");
        assert!(entry.holder_tid >= 1);

        // Timed lock expires with full holder attribution.
        let err = m
            .lock_timeout(Duration::from_millis(40), "ui::timed_wait")
            .err()
            .expect("must time out");
        match &err {
            LockFault::Timeout {
                lock,
                holder_tid,
                held_at,
                attempted_at,
                waited_ms,
                ..
            } => {
                assert_eq!(*lock, "test::CONTENDED");
                assert_eq!(*holder_tid, entry.holder_tid);
                assert_eq!(*held_at, "worker::holding");
                assert_eq!(*attempted_at, "ui::timed_wait");
                assert!(*waited_ms >= 20);
            }
            other => panic!("expected Timeout fault, got {other:?}"),
        }

        // Now verify waking waiter promptly when lock releases before deadline.
        let m_waiter = Arc::clone(&m);
        let waiter = std::thread::spawn(move || {
            let t0 = Instant::now();
            let g = m_waiter
                .lock_timeout(Duration::from_secs(3), "waiter::resume")
                .expect("waiter must acquire after release");
            (*g, t0.elapsed())
        });
        std::thread::sleep(Duration::from_millis(25));
        release.wait();

        let holder_tid = holder.join().expect("holder join");
        assert_eq!(holder_tid, entry.holder_tid);
        let (val, elapsed) = waiter.join().expect("waiter join");
        assert_eq!(val, 99);
        assert!(
            elapsed < Duration::from_millis(800),
            "condvar wakeup took too long: {elapsed:?}"
        );
    }

    #[test]
    fn poisoned_lock_faults_on_normal_lock_and_recovers_with_log() {
        drain_banners();
        let m = Arc::new(TrackedMutex::new("test::POISON", String::from("ok")));
        let m_bg = Arc::clone(&m);
        let _ = std::thread::spawn(move || {
            let mut g = m_bg
                .lock_timeout(Duration::from_millis(200), "poisoner::hold")
                .expect("acquire before panic");
            g.push_str("-mutated");
            panic!("intentional poison for unit test");
        })
        .join();

        let err = m
            .lock_timeout(Duration::from_millis(200), "caller::after_poison")
            .err()
            .expect("normal lock must return Poisoned");
        assert_eq!(
            err,
            LockFault::Poisoned {
                lock: "test::POISON",
                attempted_at: "caller::after_poison",
            }
        );

        let try_err = m
            .try_lock_tracked("caller::try_after_poison")
            .err()
            .expect("try_lock_tracked must return Poisoned");
        assert!(matches!(try_err, LockFault::Poisoned { .. }));

        // Cleanup/shutdown recovery path must succeed and preserve state.
        let g = m
            .recover_poisoned_and_log("shutdown::cleanup")
            .expect("recover_poisoned_and_log must recover");
        assert_eq!(g.as_str(), "ok-mutated");
        drop(g);

        assert!(take_lock_fault_banner().is_some());
    }

    #[test]
    fn registry_slots_are_reclaimed_on_drop_across_many_iterations() {
        let baseline = registered_lock_count();
        for i in 0..(MAX_TRACKED_LOCKS * 4) {
            let m = TrackedMutex::new("test::EPHEMERAL", i);
            let _g = m
                .lock_timeout(Duration::from_millis(50), "ephemeral::use")
                .expect("lock ephemeral");
            assert!(
                snapshot_held_locks()
                    .iter()
                    .any(|h| h.name == "test::EPHEMERAL"),
                "ephemeral lock must appear in registry while held"
            );
        }
        assert_eq!(
            registered_lock_count(),
            baseline,
            "all dropped TrackedMutex instances must release their registry slots"
        );
    }

    #[test]
    fn panic_while_holding_lock_wakes_all_concurrent_waiters_immediately() {
        drain_banners();
        let m = Arc::new(TrackedMutex::new("test::POISON_MULTI_WAITER", 0u32));
        let holder_ready = Arc::new(Barrier::new(2));
        let panic_go = Arc::new(Barrier::new(2));

        let m_a = Arc::clone(&m);
        let ready_a = Arc::clone(&holder_ready);
        let go_a = Arc::clone(&panic_go);
        let thread_a = std::thread::spawn(move || {
            let _guard = m_a
                .lock_timeout(Duration::from_secs(2), "holder::a")
                .expect("thread A acquire");
            ready_a.wait();
            go_a.wait();
            panic!("intentional panic to poison lock with multiple parked waiters");
        });

        holder_ready.wait();

        let m_b = Arc::clone(&m);
        let thread_b = std::thread::spawn(move || {
            let err = m_b
                .lock_timeout(Duration::from_secs(5), "waiter::b")
                .err()
                .expect("waiter B must receive Poisoned");
            (err, Instant::now())
        });

        let m_c = Arc::clone(&m);
        let thread_c = std::thread::spawn(move || {
            let err = m_c
                .lock_timeout(Duration::from_secs(5), "waiter::c")
                .err()
                .expect("waiter C must receive Poisoned");
            (err, Instant::now())
        });

        // Wait until both B and C are actually parked inside lock_timeout.
        let park_deadline = Instant::now() + Duration::from_secs(2);
        while m.waiters.load(Ordering::SeqCst) < 2 {
            assert!(
                Instant::now() < park_deadline,
                "timed out waiting for both waiters B & C to park"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        // Give B and C a tiny margin to enter wait_timeout after incrementing waiters.
        std::thread::sleep(Duration::from_millis(15));

        let panic_triggered_at = Instant::now();
        panic_go.wait();

        assert!(thread_a.join().is_err(), "thread A should have panicked");
        let (err_b, woke_b) = thread_b.join().expect("waiter B join");
        let (err_c, woke_c) = thread_c.join().expect("waiter C join");

        assert_eq!(
            err_b,
            LockFault::Poisoned {
                lock: "test::POISON_MULTI_WAITER",
                attempted_at: "waiter::b",
            }
        );
        assert_eq!(
            err_c,
            LockFault::Poisoned {
                lock: "test::POISON_MULTI_WAITER",
                attempted_at: "waiter::c",
            }
        );
        let elapsed_b = woke_b.saturating_duration_since(panic_triggered_at);
        let elapsed_c = woke_c.saturating_duration_since(panic_triggered_at);
        assert!(
            elapsed_b < Duration::from_millis(500),
            "waiter B took too long to wake on poison: {elapsed_b:?}"
        );
        assert!(
            elapsed_c < Duration::from_millis(500),
            "waiter C took too long to wake on poison: {elapsed_c:?}"
        );
    }

    #[test]
    fn canonical_poison_recovered_banner_matches_i18n_all_locales() {
        let banner = format_poison_recovered_banner("am_agent::SHARED", "get_playback_state");
        assert_eq!(
            banner,
            "锁状态已损坏并自动恢复 [am_agent::SHARED]（请求点: get_playback_state），已执行兜底清理"
        );
        for lang in [
            crate::i18n::ResolvedLang::ZhTw,
            crate::i18n::ResolvedLang::En,
            crate::i18n::ResolvedLang::Ja,
            crate::i18n::ResolvedLang::Ko,
        ] {
            let translated = crate::i18n::translate_ui_text_for(&banner, lang);
            assert_ne!(
                translated.as_ref(),
                banner.as_str(),
                "poison recovery banner failed to translate in {lang:?}"
            );
            assert!(translated.contains("am_agent::SHARED"));
            assert!(translated.contains("get_playback_state"));
        }
    }

    #[test]
    fn fault_banner_queue_is_bounded_to_eight_entries() {
        drain_banners();
        for i in 0..12 {
            push_lock_fault_banner(format!("fault-{i}"));
        }
        let mut collected = Vec::new();
        while let Some(msg) = take_lock_fault_banner() {
            collected.push(msg);
        }
        assert_eq!(collected.len(), MAX_FAULT_BANNERS);
        assert_eq!(collected.first().map(String::as_str), Some("fault-4"));
        assert_eq!(collected.last().map(String::as_str), Some("fault-11"));
    }
}
