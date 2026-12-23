//! Tiny sampling profiler for the thread that starts it: which functions the time goes to.
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[link(name = "dbghelp")]
extern "system" {
    fn SymInitialize(process: *mut c_void, path: *const u8, invade: i32) -> i32;
    fn SymFromAddr(process: *mut c_void, addr: u64, off: *mut u64, info: *mut u8) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetCurrentThreadId() -> u32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
    fn SuspendThread(t: *mut c_void) -> u32;
    fn ResumeThread(t: *mut c_void) -> u32;
    fn GetThreadContext(t: *mut c_void, ctx: *mut u8) -> i32;
    fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, hist: *mut c_void) -> *mut c_void;
    fn RtlVirtualUnwind(
        kind: u32,
        base: u64,
        pc: u64,
        entry: *mut c_void,
        ctx: *mut u8,
        data: *mut *mut c_void,
        frame: *mut u64,
        nv: *mut c_void,
    ) -> *mut c_void;
}

const DEPTH: usize = 48;
const RSP: usize = 0x98;
const RIP: usize = 0xF8;

#[repr(C, align(16))]
struct Context([u8; 1232]);

impl Context {
    fn get(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.0[at..at + 8].try_into().unwrap())
    }
    fn set(&mut self, at: usize, v: u64) {
        self.0[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
}

pub struct Sampler {
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<Vec<([u64; DEPTH], usize)>>,
}

impl Sampler {
    pub fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&stop);
        let id = unsafe { GetCurrentThreadId() };
        let worker = std::thread::spawn(move || unsafe {
            let thread = OpenThread(0x0002 | 0x0008 | 0x0040, 0, id) as usize;
            let mut samples = Vec::with_capacity(20_000);
            while !seen.load(Ordering::Relaxed) && samples.len() < 20_000 {
                std::thread::sleep(std::time::Duration::from_micros(500));
                let thread = thread as *mut c_void;
                let mut pcs = [0u64; DEPTH];
                let mut n = 0;
                // Nothing may allocate while the other thread is held.
                SuspendThread(thread);
                let mut ctx = Context([0; 1232]);
                ctx.0[0x30..0x34].copy_from_slice(&0x10_0003u32.to_le_bytes());
                if GetThreadContext(thread, ctx.0.as_mut_ptr()) != 0 {
                    while n < DEPTH && ctx.get(RIP) != 0 {
                        let pc = ctx.get(RIP);
                        pcs[n] = pc;
                        n += 1;
                        let mut base = 0u64;
                        let entry = RtlLookupFunctionEntry(pc, &mut base, std::ptr::null_mut());
                        if entry.is_null() {
                            let sp = ctx.get(RSP);
                            ctx.set(RIP, *(sp as *const u64));
                            ctx.set(RSP, sp + 8);
                        } else {
                            let (mut data, mut frame) = (std::ptr::null_mut(), 0u64);
                            RtlVirtualUnwind(
                                0,
                                base,
                                pc,
                                entry,
                                ctx.0.as_mut_ptr(),
                                &mut data,
                                &mut frame,
                                std::ptr::null_mut(),
                            );
                        }
                    }
                }
                ResumeThread(thread);
                samples.push((pcs, n));
            }
            samples
        });
        Self { stop, worker }
    }

    pub fn report(self, label: &str) {
        self.stop.store(true, Ordering::Relaxed);
        let samples = self.worker.join().expect("sampler");
        let process = unsafe { GetCurrentProcess() };
        unsafe { SymInitialize(process, std::ptr::null(), 1) };
        let mut names: HashMap<u64, String> = HashMap::new();
        let mut name = |pc: u64| {
            names
                .entry(pc)
                .or_insert_with(|| {
                    let mut info = vec![0u8; 88 + 512];
                    info[0..4].copy_from_slice(&88u32.to_le_bytes());
                    info[80..84].copy_from_slice(&511u32.to_le_bytes());
                    let mut off = 0u64;
                    if unsafe { SymFromAddr(process, pc, &mut off, info.as_mut_ptr()) } == 0 {
                        return "?".to_string();
                    }
                    let len = u32::from_le_bytes(info[76..80].try_into().unwrap()) as usize;
                    String::from_utf8_lossy(&info[84..84 + len.min(511)]).into_owned()
                })
                .clone()
        };
        let (mut own, mut within): (HashMap<String, usize>, HashMap<String, usize>) =
            Default::default();
        for (pcs, n) in &samples {
            let stack: Vec<String> = pcs[..*n].iter().map(|&pc| name(pc)).collect();
            if let Some(first) = stack.first() {
                *own.entry(first.clone()).or_default() += 1;
            }
            let mut once: Vec<&String> = stack.iter().collect();
            once.sort_unstable();
            once.dedup();
            for f in once {
                *within.entry(f.clone()).or_default() += 1;
            }
        }
        if let Ok(f) = std::env::var("AM_LIGHT_PROFILE_CALLERS") {
            let mut stacks: HashMap<String, usize> = HashMap::new();
            for (pcs, n) in &samples {
                let stack: Vec<String> = pcs[..*n].iter().map(|&pc| name(pc)).collect();
                if let Some(at) = stack.iter().position(|s| s.contains(&f)) {
                    let callers: Vec<&str> = stack[at..].iter().take(16).map(String::as_str).collect();
                    *stacks.entry(callers.join(" < ")).or_default() += 1;
                }
            }
            let mut list: Vec<_> = stacks.into_iter().collect();
            list.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            for (s, n) in list.into_iter().take(4) {
                println!("[PROF] {label} callers {n} {s}");
            }
        }
        for (what, map, top) in [("own", own, 14), ("within", within, 60)] {
            let mut list: Vec<_> = map.into_iter().collect();
            list.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            for (f, n) in list.into_iter().take(top) {
                let pct = 100.0 * n as f64 / samples.len().max(1) as f64;
                println!("[PROF] {label} {what} {pct:5.1}% {}", &f[..f.len().min(150)]);
            }
        }
    }
}
