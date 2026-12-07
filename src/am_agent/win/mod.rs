use super::*;
use std::ffi::c_void;
use std::fs;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicI32;
use std::sync::Once;

pub(in crate::am_agent::win) const AMP_PROXY_DLL_BYTES: &[u8] = include_bytes!("../../../c_proxy/amp_proxy.dll");

pub(in crate::am_agent::win) type HRESULT = i32;
pub(in crate::am_agent::win) type ULONG = u32;
pub(in crate::am_agent::win) type HSTRING = *mut c_void;
pub(in crate::am_agent::win) type HANDLE = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::am_agent::win) struct GUID {
    pub(in crate::am_agent::win) data1: u32,
    pub(in crate::am_agent::win) data2: u16,
    pub(in crate::am_agent::win) data3: u16,
    pub(in crate::am_agent::win) data4: [u8; 8],
}

pub(in crate::am_agent::win) const IID_IUNKNOWN: GUID = GUID {
    data1: 0x0000_0000,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
pub(in crate::am_agent::win) const IID_IASYNC_INFO: GUID = GUID {
    data1: 0x0000_0036,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
pub(in crate::am_agent::win) const CLSID_AMP_MUSIC_LIBRARY: GUID = GUID {
    data1: 0x68E7_097C,
    data2: 0xF969,
    data3: 0x4006,
    data4: [0xAA, 0xC3, 0x95, 0x11, 0x5F, 0x0E, 0xD1, 0xC4],
};
pub(in crate::am_agent::win) const IID_IAMP_LIBRARY: GUID = GUID {
    data1: 0xF707_A913,
    data2: 0xE0CE,
    data3: 0x4FD4,
    data4: [0xBC, 0xE3, 0x42, 0x5D, 0xD1, 0x53, 0x28, 0x5B],
};
pub(in crate::am_agent::win) const IID_IPLAYBACK_EVENT_DELEGATE: GUID = GUID {
    data1: 0xF0E2_09BE,
    data2: 0x7FB1,
    data3: 0x5E1E,
    data4: [0x98, 0x79, 0xB6, 0x22, 0xAE, 0x7C, 0xCA, 0x41],
};
pub(in crate::am_agent::win) const IID_IPLAYBACK_EVENT_CB_DELEGATE: GUID = GUID {
    data1: 0xC153_DB3C,
    data2: 0xA412,
    data3: 0x5A70,
    data4: [0xA8, 0xF9, 0x55, 0xEF, 0x31, 0x87, 0x8E, 0xE3],
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(in crate::am_agent::win) struct EventRegistrationToken {
    pub(in crate::am_agent::win) value: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(in crate::am_agent::win) struct RegisterClientResult {
    pub(in crate::am_agent::win) client_id: u32,
    pub(in crate::am_agent::win) persistent_machine_id: u64,
    pub(in crate::am_agent::win) status: i32,
}

#[repr(C)]
pub(in crate::am_agent::win) struct IAMPLibrary {
    pub(in crate::am_agent::win) lp_vtbl: *const IAMPLibraryVtbl,
}

#[repr(C)]
pub(in crate::am_agent::win) struct IAMPLibraryVtbl {
    // IUnknown
    pub(in crate::am_agent::win) query_interface: unsafe extern "system" fn(*mut IAMPLibrary, *const GUID, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) add_ref: unsafe extern "system" fn(*mut IAMPLibrary) -> ULONG,
    pub(in crate::am_agent::win) release: unsafe extern "system" fn(*mut IAMPLibrary) -> ULONG,
    // IInspectable
    pub(in crate::am_agent::win) get_iids: unsafe extern "system" fn(*mut IAMPLibrary, *mut ULONG, *mut *mut GUID) -> HRESULT,
    pub(in crate::am_agent::win) get_runtime_class_name: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) get_trust_level: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
    // IAMPLibrary
    pub(in crate::am_agent::win) get_version: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) get_server_info: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) get_state: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) setup: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut u32, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) cleanup: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) media_app_starting: unsafe extern "system" fn(*mut IAMPLibrary, i32, *mut HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) media_app_quitting: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) media_app_get_library_info_async: unsafe extern "system" fn(*mut IAMPLibrary, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) media_app_open_library_async: unsafe extern "system" fn(*mut IAMPLibrary, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) media_app_set_library_location_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) media_app_exec_fetch_request_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) media_app_release_fetch_request_write_stream: unsafe extern "system" fn(*mut IAMPLibrary, u64, u64, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) media_app_close_fetch_request: unsafe extern "system" fn(*mut IAMPLibrary, u64, u64, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) media_app_exec_agent_command_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) get_client_id: unsafe extern "system" fn(*mut IAMPLibrary, *mut u32) -> HRESULT,
    pub(in crate::am_agent::win) get_media_domains_opened: unsafe extern "system" fn(*mut IAMPLibrary, *mut u8) -> HRESULT,
    pub(in crate::am_agent::win) get_server_protocol_version: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) register_library_client: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, u32, *mut RegisterClientResult) -> HRESULT,
    pub(in crate::am_agent::win) get_domain_info_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) open_domains_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) close_domains_for_client_id: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut i32) -> HRESULT,
    pub(in crate::am_agent::win) send_db_changes_to_library_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) fetch_library_from_revision_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, u8, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) save_agent_log_to_file_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, HSTRING, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) add_playback_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_playback_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_playback_event_with_callback_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_playback_event_with_callback_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) playback_event_response: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) add_fetch_invalidation_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_fetch_invalidation_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_activity_state_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_activity_state_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_cloud_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_cloud_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_store_services_ui_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_store_services_ui_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) store_services_ui_event_response: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING) -> HRESULT,
    pub(in crate::am_agent::win) add_busy_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_busy_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_library_revision_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_library_revision_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) add_device_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) remove_device_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
    pub(in crate::am_agent::win) kill: unsafe extern "system" fn(*mut IAMPLibrary) -> HRESULT,
}

#[repr(C)]
pub(in crate::am_agent::win) struct PROCESSENTRY32W {
    pub(in crate::am_agent::win) dw_size: u32,
    pub(in crate::am_agent::win) cnt_usage: u32,
    pub(in crate::am_agent::win) th32_process_id: u32,
    pub(in crate::am_agent::win) th32_default_heap_id: usize,
    pub(in crate::am_agent::win) th32_module_id: u32,
    pub(in crate::am_agent::win) cnt_threads: u32,
    pub(in crate::am_agent::win) th32_parent_process_id: u32,
    pub(in crate::am_agent::win) pc_pri_class_base: i32,
    pub(in crate::am_agent::win) dw_flags: u32,
    pub(in crate::am_agent::win) sz_exe_file: [u16; 260],
}

#[link(name = "ole32")]
extern "system" {
    pub(in crate::am_agent::win) fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> HRESULT;
    pub(in crate::am_agent::win) fn CoUninitialize();
    pub(in crate::am_agent::win) fn CoInitializeSecurity(
        p_sec_desc: *mut c_void,
        c_auth_svc: i32,
        as_auth_svc: *mut c_void,
        p_reserved1: *mut c_void,
        dw_authn_level: u32,
        dw_imp_level: u32,
        p_auth_list: *mut c_void,
        dw_capabilities: u32,
        p_reserved3: *mut c_void,
    ) -> HRESULT;
    pub(in crate::am_agent::win) fn CoCreateInstance(
        rclsid: *const GUID,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT;
}

#[link(name = "runtimeobject")]
extern "system" {
    pub(in crate::am_agent::win) fn WindowsCreateString(source_string: *const u16, length: u32, string: *mut HSTRING) -> HRESULT;
    pub(in crate::am_agent::win) fn WindowsDeleteString(string: HSTRING) -> HRESULT;
    pub(in crate::am_agent::win) fn WindowsGetStringRawBuffer(string: HSTRING, length: *mut u32) -> *const u16;
}

#[link(name = "kernel32")]
extern "system" {
    pub(in crate::am_agent::win) fn GetCurrentProcessId() -> u32;
    pub(in crate::am_agent::win) fn GetLastError() -> u32;
    pub(in crate::am_agent::win) fn CloseHandle(h_object: HANDLE) -> i32;
    pub(in crate::am_agent::win) fn OpenFileMappingA(
        dw_desired_access: u32,
        b_inherit_handle: i32,
        lp_name: *const u8,
    ) -> HANDLE;
    pub(in crate::am_agent::win) fn MapViewOfFile(
        h_file_mapping_object: HANDLE,
        dw_desired_access: u32,
        dw_file_offset_high: u32,
        dw_file_offset_low: u32,
        dw_number_of_bytes_to_map: usize,
    ) -> *const c_void;
    pub(in crate::am_agent::win) fn UnmapViewOfFile(lp_base_address: *const c_void) -> i32;
    pub(in crate::am_agent::win) fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> HANDLE;
    pub(in crate::am_agent::win) fn Process32FirstW(h_snapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
    pub(in crate::am_agent::win) fn Process32NextW(h_snapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
    pub(in crate::am_agent::win) fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> HANDLE;
    pub(in crate::am_agent::win) fn TerminateProcess(h_process: HANDLE, u_exit_code: u32) -> i32;
}

pub(in crate::am_agent::win) const FILE_MAP_READ: u32 = 0x0004;

pub(in crate::am_agent::win) struct MappedSharedMemoryGuard {
    pub(in crate::am_agent::win) handle: HANDLE,
    pub(in crate::am_agent::win) view: *const c_void,
    pub(in crate::am_agent::win) len: usize,
}

impl MappedSharedMemoryGuard {
    pub(in crate::am_agent::win) unsafe fn open_read(name: &str, size: usize) -> Result<Self, String> {
        if name.is_empty() || name.as_bytes().contains(&0) {
            return Err("共享内存名称无效".to_string());
        }
        if size == 0 || size > isize::MAX as usize {
            return Err(format!("共享内存大小非法: {size}"));
        }
        let mut c_name = Vec::with_capacity(name.len() + 1);
        c_name.extend_from_slice(name.as_bytes());
        c_name.push(0);
        let handle = OpenFileMappingA(FILE_MAP_READ, 0, c_name.as_ptr());
        if handle.is_null() {
            let gle = GetLastError();
            return Err(format!(
                "OpenFileMappingA('{name}') 失败 (GetLastError={gle})"
            ));
        }
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size);
        if view.is_null() {
            let gle = GetLastError();
            let _ = CloseHandle(handle);
            return Err(format!(
                "MapViewOfFile('{name}', {size}) 失败 (GetLastError={gle})"
            ));
        }
        Ok(Self {
            handle,
            view,
            len: size,
        })
    }

    pub(in crate::am_agent::win) fn as_bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view as *const u8, self.len) }
    }
}

impl Drop for MappedSharedMemoryGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.view.is_null() {
                let _ = UnmapViewOfFile(self.view);
                self.view = null();
            }
            if !self.handle.is_null() {
                let _ = CloseHandle(self.handle);
                self.handle = null_mut();
            }
        }
    }
}

pub(in crate::am_agent::win) struct FetchRequestCleanupGuard {
    pub(in crate::am_agent::win) lib: *mut IAMPLibrary,
    pub(in crate::am_agent::win) dbid: u64,
    pub(in crate::am_agent::win) fid: u64,
}

impl Drop for FetchRequestCleanupGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.lib.is_null() && self.dbid != 0 && self.fid != 0 {
                let mut st_rel: i32 = 0;
                let _ = ((*(*self.lib).lp_vtbl)
                    .media_app_release_fetch_request_write_stream)(
                    self.lib,
                    self.dbid,
                    self.fid,
                    &mut st_rel,
                );
                let mut st_cls: i32 = 0;
                let _ = ((*(*self.lib).lp_vtbl).media_app_close_fetch_request)(
                    self.lib,
                    self.dbid,
                    self.fid,
                    &mut st_cls,
                );
            }
        }
    }
}

pub(in crate::am_agent::win) enum LibraryResolveError {
    NotSynced(String),
    Transport(String),
}

impl LibraryResolveError {
    pub(in crate::am_agent::win) fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    pub(in crate::am_agent::win) fn as_str(&self) -> &str {
        match self {
            Self::NotSynced(s) | Self::Transport(s) => s.as_str(),
        }
    }

    pub(in crate::am_agent::win) fn into_message(self) -> String {
        match self {
            Self::NotSynced(s) | Self::Transport(s) => s,
        }
    }
}

pub(in crate::am_agent::win) struct WindowStartResult {
    pub(in crate::am_agent::win) response: PlistValue,
    pub(in crate::am_agent::win) chosen_library_item_id: Option<String>,
    pub(in crate::am_agent::win) used_library_params: bool,
}

pub(in crate::am_agent::win) fn cache_library_item_meta(track: &AgentTrackInput, library_item_id: &str) {
    if library_item_id.is_empty() {
        return;
    }
    if let Ok(mut snap) = SHARED.write() {
        let meta = snap
            .track_cache
            .get(track.id.trim())
            .cloned()
            .or_else(|| snap.track_cache.get(track.effective_adam_id_str()).cloned())
            .unwrap_or_else(|| CachedTrackMeta {
                title: track.name.clone(),
                artist: track.artist_name.clone(),
                album: track.album_name.clone(),
                duration_sec: track.duration_sec,
                artwork_url: track.artwork_url.clone(),
                audio_quality: format_audio_traits_badge(&track.audio_traits),
            });
        snap.track_cache.insert(library_item_id.to_string(), meta);
        if !track.audio_traits.is_empty() {
            snap.track_traits_cache
                .insert(library_item_id.to_string(), track.audio_traits.clone());
        }
    }
}

#[link(name = "user32")]
extern "system" {
    pub(in crate::am_agent::win) fn EnumWindows(lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32, l_param: isize) -> i32;
    pub(in crate::am_agent::win) fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
    pub(in crate::am_agent::win) fn GetClassNameW(h_wnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
    pub(in crate::am_agent::win) fn PostMessageW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> i32;
    pub(in crate::am_agent::win) fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
    pub(in crate::am_agent::win) fn IsIconic(h_wnd: *mut c_void) -> i32;
    pub(in crate::am_agent::win) fn ShowWindow(h_wnd: *mut c_void, n_cmd_show: i32) -> i32;
    pub(in crate::am_agent::win) fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
    pub(in crate::am_agent::win) fn MessageBoxW(
        h_wnd: *mut c_void,
        lp_text: *const u16,
        lp_caption: *const u16,
        u_type: u32,
    ) -> i32;
}

// COM delegate singletons for PlaybackEventDelegate & PlaybackEventWithCallbackDelegate (1:1 from proven am-light)
#[repr(C)]
pub(in crate::am_agent::win) struct PlaybackDelegateVtbl {
    pub(in crate::am_agent::win) query_interface: unsafe extern "system" fn(*mut PlaybackDelegateObj, *const GUID, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) add_ref: unsafe extern "system" fn(*mut PlaybackDelegateObj) -> ULONG,
    pub(in crate::am_agent::win) release: unsafe extern "system" fn(*mut PlaybackDelegateObj) -> ULONG,
    pub(in crate::am_agent::win) invoke: unsafe extern "system" fn(*mut PlaybackDelegateObj, u32, HSTRING) -> HRESULT,
}

#[repr(C)]
pub(in crate::am_agent::win) struct PlaybackDelegateObj {
    pub(in crate::am_agent::win) lp_vtbl: *const PlaybackDelegateVtbl,
    pub(in crate::am_agent::win) ref_count: AtomicI32,
}

unsafe impl Sync for PlaybackDelegateObj {}

unsafe extern "system" fn pb_qi(
    this: *mut PlaybackDelegateObj,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || riid.is_null() {
        return -2147467261i32; // E_POINTER
    }
    let iid = *riid;
    // Reject IID_IAgileObject so AMPLibraryAgent's `make_agile_delegate` wraps our out-of-proc proxy
    // via `RoGetAgileReference`, enabling cross-apartment STA -> MTA invocation instead of `RPC_E_WRONG_THREAD`!
    if iid == IID_IUNKNOWN || iid == IID_IPLAYBACK_EVENT_DELEGATE {
        *ppv = this as *mut c_void;
        (*this).ref_count.fetch_add(1, Ordering::Relaxed);
        0
    } else {
        *ppv = null_mut();
        -2147467262i32 // E_NOINTERFACE
    }
}

unsafe extern "system" fn pb_add_ref(this: *mut PlaybackDelegateObj) -> ULONG {
    ((*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1) as ULONG
}

unsafe extern "system" fn pb_release(this: *mut PlaybackDelegateObj) -> ULONG {
    ((*this).ref_count.fetch_sub(1, Ordering::Relaxed) - 1).max(1) as ULONG
}

pub(in crate::am_agent::win) static PB_EVENT_COUNT: AtomicU64 = AtomicU64::new(0);
pub(in crate::am_agent::win) static LAST_PB_REG_HRS: AtomicU64 = AtomicU64::new(0);
pub(in crate::am_agent::win) static LAST_PB_REG_TOKS: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn pb_invoke(
    _this: *mut PlaybackDelegateObj,
    _message: u32,
    params_dict: HSTRING,
) -> HRESULT {
    PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
    let hex = hstring_to_rust(params_dict);
    if let Ok(plist) = decode_bplist_hex(&hex) {
        handle_incoming_playback_event(&plist);
    }
    0
}

pub(in crate::am_agent::win) static PB_VTBL: PlaybackDelegateVtbl = PlaybackDelegateVtbl {
    query_interface: pb_qi,
    add_ref: pb_add_ref,
    release: pb_release,
    invoke: pb_invoke,
};

pub(in crate::am_agent::win) static mut PB_DELEGATE: PlaybackDelegateObj = PlaybackDelegateObj {
    lp_vtbl: &PB_VTBL,
    ref_count: AtomicI32::new(1),
};

#[repr(C)]
pub(in crate::am_agent::win) struct PlaybackCbDelegateVtbl {
    pub(in crate::am_agent::win) query_interface: unsafe extern "system" fn(*mut PlaybackCbDelegateObj, *const GUID, *mut *mut c_void) -> HRESULT,
    pub(in crate::am_agent::win) add_ref: unsafe extern "system" fn(*mut PlaybackCbDelegateObj) -> ULONG,
    pub(in crate::am_agent::win) release: unsafe extern "system" fn(*mut PlaybackCbDelegateObj) -> ULONG,
    pub(in crate::am_agent::win) invoke: unsafe extern "system" fn(*mut PlaybackCbDelegateObj, u32, u32, HSTRING) -> HRESULT,
}

#[repr(C)]
pub(in crate::am_agent::win) struct PlaybackCbDelegateObj {
    pub(in crate::am_agent::win) lp_vtbl: *const PlaybackCbDelegateVtbl,
    pub(in crate::am_agent::win) ref_count: AtomicI32,
}

unsafe impl Sync for PlaybackCbDelegateObj {}

/// Synchronized holder for the active `IAMPLibrary` COM proxy raw address.
/// `pbcb_invoke` calls `AddRef` while holding this short mutex and releases strictly outside,
/// while `AgentSession::shutdown` / `Drop` clears this mutex BEFORE calling `release(self.lib)`,
/// eliminating any use-after-free race between out-of-proc COM callbacks and teardown.
pub(in crate::am_agent::win) static ACTIVE_LIB_LOCK: Lazy<Mutex<usize>> = Lazy::new(|| Mutex::new(0));

pub(in crate::am_agent::win) fn set_active_lib_ptr(lib: *mut IAMPLibrary) {
    let mut g = ACTIVE_LIB_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *g = lib as usize;
}

pub(in crate::am_agent::win) fn clear_active_lib_ptr_if_matches(lib: *mut IAMPLibrary) {
    let mut g = ACTIVE_LIB_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if lib.is_null() || *g == (lib as usize) {
        *g = 0;
    }
}

pub(in crate::am_agent::win) unsafe fn acquire_active_lib_ref() -> *mut IAMPLibrary {
    let g = ACTIVE_LIB_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let raw = *g as *mut IAMPLibrary;
    if !raw.is_null() {
        let _ = ((*(*raw).lp_vtbl).add_ref)(raw);
    }
    raw
}

unsafe extern "system" fn pbcb_qi(
    this: *mut PlaybackCbDelegateObj,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || riid.is_null() {
        return -2147467261i32;
    }
    let iid = *riid;
    if iid == IID_IUNKNOWN || iid == IID_IPLAYBACK_EVENT_CB_DELEGATE {
        *ppv = this as *mut c_void;
        (*this).ref_count.fetch_add(1, Ordering::Relaxed);
        0
    } else {
        *ppv = null_mut();
        -2147467262i32
    }
}

unsafe extern "system" fn pbcb_add_ref(this: *mut PlaybackCbDelegateObj) -> ULONG {
    ((*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1) as ULONG
}

unsafe extern "system" fn pbcb_release(this: *mut PlaybackCbDelegateObj) -> ULONG {
    ((*this).ref_count.fetch_sub(1, Ordering::Relaxed) - 1).max(1) as ULONG
}

unsafe extern "system" fn pbcb_invoke(
    _this: *mut PlaybackCbDelegateObj,
    event_id: u32,
    _message: u32,
    params_dict: HSTRING,
) -> HRESULT {
    PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
    let hex = hstring_to_rust(params_dict);
    if let Ok(plist) = decode_bplist_hex(&hex) {
        handle_incoming_playback_event(&plist);
    }
    let lib = acquire_active_lib_ref();
    if !lib.is_null() {
        if let Ok(h_empty) = rust_to_hstring(&empty_dict_hex()) {
            let _ = ((*(*lib).lp_vtbl).playback_event_response)(lib, event_id, h_empty);
            let _ = WindowsDeleteString(h_empty);
        }
        let _ = ((*(*lib).lp_vtbl).release)(lib);
    }
    0
}

pub(in crate::am_agent::win) static PBCB_VTBL: PlaybackCbDelegateVtbl = PlaybackCbDelegateVtbl {
    query_interface: pbcb_qi,
    add_ref: pbcb_add_ref,
    release: pbcb_release,
    invoke: pbcb_invoke,
};

pub(in crate::am_agent::win) static mut PBCB_DELEGATE: PlaybackCbDelegateObj = PlaybackCbDelegateObj {
    lp_vtbl: &PBCB_VTBL,
    ref_count: AtomicI32::new(1),
};

pub(in crate::am_agent::win) fn handle_incoming_playback_event(plist: &PlistValue) {
    let root = plist.get("responseDict").unwrap_or(plist);
    let time_d = root.get("time");
    let ctrl_d = root.get("controls");
    let now_d = root.get("nowplaying");
    let media_d = root
        .get("media")
        .or_else(|| now_d.and_then(|n| n.get("media")));

    let cbp_opt = root
        .get("canBePositioned")
        .or_else(|| time_d.and_then(|d| d.get("canBePositioned")))
        .and_then(PlistValue::as_bool);
    let scrubber_opt = root
        .get("scrubberState")
        .or_else(|| time_d.and_then(|d| d.get("scrubberState")))
        .and_then(PlistValue::as_str);
    let cur_time_opt = root
        .get("currentTime")
        .or_else(|| time_d.and_then(|d| d.get("currentTime")))
        .or_else(|| now_d.and_then(|d| d.get("currentTime")))
        .and_then(PlistValue::as_f64);
    let dur_opt = root
        .get("duration")
        .or_else(|| now_d.and_then(|d| d.get("duration")))
        .or_else(|| time_d.and_then(|d| d.get("duration")))
        .and_then(PlistValue::as_f64);

    // Authoritative AMPLibraryAgent controls decoding (`AMP.Services.dll` `HandleUpdatePlayerStateEvent`):
    // - `playButtonState == "pause"` => CanPause=true (player IS actively playing audio!)
    // - `playButtonState == "play"`  => CanPlay=true  (player is paused or still preparing!)
    // - `playButtonState == "stop"`  => player is stopped!
    // Note: `controls.targetRate` is already 1.0 DURING network buffering, so never treat `targetRate`
    // alone as active audio onset while `scrubberState == "indeterminate"` or `!canBePositioned`!
    let explicit_is_playing = root.get("isPlaying").and_then(PlistValue::as_bool);
    let play_btn_state = root
        .get("playButtonState")
        .or_else(|| ctrl_d.and_then(|d| d.get("playButtonState")))
        .and_then(PlistValue::as_str);
    let target_rate_opt = root
        .get("targetRate")
        .or_else(|| ctrl_d.and_then(|d| d.get("targetRate")))
        .and_then(PlistValue::as_f64);

    let np_pqi = now_d.and_then(|d| d.get("pqiID")).and_then(PlistValue::as_u64);
    let np_desc = now_d.and_then(|d| d.get("descriptor")).cloned();
    let np_ids = extract_track_identities_from_desc(np_desc.as_ref())
        .merge_fallback(extract_track_identities_from_desc(now_d));
    let np_aid = np_ids.primary_id.clone();
    let np_cloud_id = np_ids.cloud_universal_id.as_deref();
    let np_lib_id = np_ids.library_item_id.as_deref();
    let np_title = now_d
        .and_then(|d| d.get("line1").or_else(|| d.get("name")))
        .and_then(PlistValue::as_str);
    let np_artist = now_d.and_then(|d| d.get("artist")).and_then(PlistValue::as_str);
    let np_album = now_d.and_then(|d| d.get("album")).and_then(PlistValue::as_str);
    let np_line2 = now_d.and_then(|d| d.get("line2")).and_then(PlistValue::as_str);

    let lyr_state = root
        .get("lyricsState")
        .or_else(|| now_d.and_then(|d| d.get("lyricsState")))
        .and_then(PlistValue::as_str);
    let lyr_body = root
        .get("lyrics")
        .or_else(|| now_d.and_then(|d| d.get("lyrics")))
        .and_then(PlistValue::as_str);

    let sr_opt = root
        .get("audioFormatSampleRate")
        .or_else(|| media_d.and_then(|d| d.get("audioFormatSampleRate")))
        .or_else(|| media_d.and_then(|d| d.get("sampleRate")))
        .and_then(PlistValue::as_u64);
    let bd_opt = root
        .get("audioFormatBitDepth")
        .or_else(|| media_d.and_then(|d| d.get("audioFormatBitDepth")))
        .or_else(|| media_d.and_then(|d| d.get("bitDepth")))
        .and_then(PlistValue::as_u64);
    let fmt_opt = root
        .get("audioFormat")
        .or_else(|| media_d.and_then(|d| d.get("audioFormat")))
        .and_then(PlistValue::as_str);

    let now_inst = Instant::now();
    let mut changed = false;
    let mut mismatch_to_log: Option<MismatchLogRecord> = None;
    if let Ok(mut snap) = SHARED.write() {
        let was_advancing = snap.status == "Playing"
            && !snap.awaiting_audio_onset
            && !snap.scrubber_indeterminate
            && snap.seeking_in_flight == 0
            && snap.anchor_instant.is_some();
        let mut just_switched_pqi = false;

        let incoming_artist = np_artist
            .filter(|s| !s.is_empty())
            .or_else(|| {
                np_line2
                    .filter(|s| !s.is_empty())
                    .map(|l2| l2.split_once(" — ").map(|(ar, _)| ar).unwrap_or(l2))
            });
        let scrubber_is_indet_pkt = scrubber_opt.is_some_and(|sc| {
            sc.eq_ignore_ascii_case("indeterminate") || sc.eq_ignore_ascii_case("unknown")
        });

        // 1. Update `nowplaying` item identity (`pqiID` / `descriptor` / `storeAdamID`) while
        // strictly rejecting in-flight callbacks belonging to the outgoing `transition_from_pqi`!
        if let Some(pqi) = np_pqi {
            let is_stale_outgoing = snap.transition_from_pqi == Some(pqi)
                && snap
                    .track_started_at
                    .is_none_or(|t0| t0.elapsed() < OUTGOING_PQI_GUARD_MAX_AGE)
                && (snap.cmd_in_flight
                    || snap.pending_play_tracks
                    || cur_time_opt.is_none_or(|t| t >= 0.5));
            if is_stale_outgoing {
                return;
            }

            if scrubber_is_indet_pkt {
                snap.scrubber_indeterminate = true;
            }

            let incoming_is_placeholder = snap.is_unsettled_placeholder_metadata(
                np_aid.as_deref(),
                np_title,
                incoming_artist,
            );
            let settled_np_aid = (!incoming_is_placeholder)
                .then_some(np_aid.as_ref())
                .flatten();

            if !incoming_is_placeholder {
                if let Some(desc) = np_desc.clone() {
                    snap.current_descriptor = Some(desc);
                }
            }

            if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                np_aid.as_deref(),
                np_cloud_id,
                np_lib_id,
                np_title,
                incoming_artist,
                Some(pqi),
                "playback_event",
            ) {
                mismatch_to_log = Some(rec);
                changed = true;
            }
            snap.clear_skip_expectation_if_track_changed(
                Some(pqi),
                settled_np_aid.map(String::as_str),
            );

            let expected_req_id = snap.requested_track_id.clone();
            let expected_lib_id = snap.requested_library_item_id.clone();

            if snap.pending_play_tracks {
                snap.pqi_id = Some(pqi);
                // Keep `transition_from_pqi` and `pending_play_tracks` armed across intermediate
                // connecting placeholders ("正在连接…" / DBID=1) so a delayed callback from the
                // outgoing track cannot bypass the outgoing guard, emit a false mismatch, or
                // prematurely mark the new epoch settled while `AMPLibraryAgent` is preflighting.
                if !incoming_is_placeholder {
                    snap.transition_from_pqi = None;
                    snap.pending_play_tracks = false;
                    snap.resolved_epoch = snap.cmd_epoch.max(1);
                }
                if let Some(resolved_aid) = settled_np_aid {
                    if let Some(ref cur_aid) = snap.adam_id.clone() {
                        if cur_aid != resolved_aid {
                            let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                if let Some(meta) = snap.track_cache.get(cur_aid).cloned() {
                                    if should_alias_cached_track_meta_with_identities(
                                        cur_aid,
                                        resolved_aid,
                                        &meta,
                                        np_title,
                                        incoming_artist,
                                        np_cloud_id,
                                        np_lib_id,
                                        expected_req_id.as_deref(),
                                        expected_lib_id.as_deref(),
                                    ) {
                                        snap.track_cache.insert(resolved_aid.clone(), meta);
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            snap.adam_id = Some(resolved_aid.clone());
                            if !aliased {
                                if let Some(meta) = snap
                                    .track_cache
                                    .get_cloned_touch(resolved_aid)
                                    .or_else(|| {
                                        np_cloud_id
                                            .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                    })
                                    .or_else(|| {
                                        np_lib_id
                                            .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                    })
                                {
                                    if !meta.title.is_empty() {
                                        snap.title = meta.title;
                                    }
                                    snap.artist = meta.artist;
                                    snap.album = meta.album;
                                    snap.artwork_url = meta.artwork_url;
                                    snap.audio_quality = meta.audio_quality;
                                    if meta.duration_sec > 0.0 {
                                        snap.duration_sec = meta.duration_sec;
                                    }
                                } else if np_title
                                    .is_some_and(|t| !t.is_empty() && t != snap.title)
                                {
                                    snap.artwork_url = None;
                                    snap.audio_quality = None;
                                    if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                                        snap.title = t.to_string();
                                    }
                                    if let Some(ar) = incoming_artist.filter(|s| !s.is_empty())
                                    {
                                        snap.artist = ar.to_string();
                                    }
                                    if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                                        snap.album = al.to_string();
                                    }
                                }
                            }
                        }
                    } else {
                        snap.adam_id = Some(resolved_aid.clone());
                    }
                }
                snap.recompute_current_stream_specs();
                changed = true;
            } else {
                let pqi_switched = snap.pqi_id.is_some_and(|old| old != pqi);
                snap.pqi_id = Some(pqi);
                if !incoming_is_placeholder && snap.transition_from_pqi == Some(pqi) {
                    snap.transition_from_pqi = None;
                    snap.resolved_epoch = snap.cmd_epoch.max(1);
                }
                if pqi_switched {
                    just_switched_pqi = true;
                    if !incoming_is_placeholder {
                        snap.transition_from_pqi = None;
                    }
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                    snap.resolved_epoch = snap
                        .cmd_epoch
                        .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                        .max(1);
                    snap.active = true;
                    snap.track_started_at = Some(now_inst);
                    snap.play_btn_shows_pause = false;
                    snap.live_agent_sample_rate = None;
                    snap.live_agent_bit_depth = None;
                    snap.live_agent_format = None;
                    if !incoming_is_placeholder {
                        snap.requested_track_id = np_cloud_id.map(str::to_string);
                        snap.requested_library_item_id = np_lib_id.map(str::to_string);
                        snap.duration_sec = dur_opt.filter(|&d| d > 0.0).unwrap_or(0.0);
                        snap.artwork_url = None;
                        snap.audio_quality = None;
                    }
                    if cur_time_opt.is_none_or(|t| t <= 0.02) {
                        snap.anchor_pos_sec = cur_time_opt.unwrap_or(0.0).max(0.0);
                        snap.anchor_instant = None;
                        snap.awaiting_audio_onset = true;
                        snap.onset_playing_confirmed_at = None;
                        if play_btn_state.is_none() && explicit_is_playing.is_none() {
                            snap.status = "Paused".to_string();
                        }
                    }
                    if let Some(aid) = settled_np_aid {
                        snap.adam_id = Some(aid.clone());
                        let cached_hit = snap
                            .track_cache
                            .get_cloned_touch(aid)
                            .or_else(|| {
                                np_cloud_id
                                    .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                            })
                            .or_else(|| {
                                np_lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                            });
                        if let Some(meta) = cached_hit {
                            if !snap.track_cache.contains_key(aid) {
                                snap.track_cache.insert(aid.clone(), meta.clone());
                            }
                            if !meta.title.is_empty() {
                                snap.title = meta.title;
                            }
                            snap.artist = meta.artist;
                            snap.album = meta.album;
                            snap.artwork_url = meta.artwork_url;
                            snap.audio_quality = meta.audio_quality;
                            if snap.duration_sec <= 0.0 && meta.duration_sec > 0.0 {
                                snap.duration_sec = meta.duration_sec;
                            }
                        }
                    } else if !incoming_is_placeholder
                        && np_title.is_some_and(|t| !t.is_empty() && t != snap.title)
                    {
                        snap.adam_id = None;
                    }
                    if !incoming_is_placeholder {
                        if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                            if snap
                                .adam_id
                                .as_ref()
                                .is_none_or(|id| !snap.track_cache.contains_key(id))
                            {
                                snap.title = t.to_string();
                            }
                        }
                        if let Some(ar) = np_artist.filter(|s| !s.is_empty()) {
                            snap.artist = ar.to_string();
                        } else if let Some(l2) = np_line2.filter(|s| !s.is_empty()) {
                            if let Some((ar, al)) = l2.split_once(" — ") {
                                snap.artist = ar.to_string();
                                snap.album = al.to_string();
                            } else {
                                snap.artist = l2.to_string();
                            }
                        }
                        if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                            snap.album = al.to_string();
                        }
                    }
                    snap.recompute_current_stream_specs();
                    changed = true;
                } else if snap.adam_id.is_none() && settled_np_aid.is_some() {
                    if let Some(aid) = settled_np_aid {
                        snap.adam_id = Some(aid.clone());
                        if let Some(meta) = snap
                            .track_cache
                            .get_cloned_touch(aid)
                            .or_else(|| {
                                np_cloud_id
                                    .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                            })
                            .or_else(|| {
                                np_lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                            })
                        {
                            if snap.artwork_url.is_none() {
                                snap.artwork_url = meta.artwork_url;
                            }
                            if snap.audio_quality.is_none() {
                                snap.audio_quality = meta.audio_quality;
                            }
                        }
                    }
                    snap.recompute_current_stream_specs();
                    changed = true;
                } else if snap.transition_from_pqi.is_none() {
                    if let (Some(ref cur_aid), Some(resolved_aid)) =
                        (&snap.adam_id.clone(), settled_np_aid)
                    {
                        if cur_aid != resolved_aid {
                            let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                if let Some(meta) = snap.track_cache.get(cur_aid).cloned() {
                                    if should_alias_cached_track_meta_with_identities(
                                        cur_aid,
                                        resolved_aid,
                                        &meta,
                                        np_title,
                                        incoming_artist,
                                        np_cloud_id,
                                        np_lib_id,
                                        expected_req_id.as_deref(),
                                        expected_lib_id.as_deref(),
                                    ) {
                                        snap.track_cache.insert(resolved_aid.clone(), meta);
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            snap.adam_id = Some(resolved_aid.clone());
                            if !aliased {
                                if let Some(meta) = snap
                                    .track_cache
                                    .get_cloned_touch(resolved_aid)
                                    .or_else(|| {
                                        np_cloud_id
                                            .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                    })
                                    .or_else(|| {
                                        np_lib_id
                                            .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                    })
                                {
                                    if !meta.title.is_empty() {
                                        snap.title = meta.title;
                                    }
                                    snap.artist = meta.artist;
                                    snap.album = meta.album;
                                    snap.artwork_url = meta.artwork_url;
                                    snap.audio_quality = meta.audio_quality;
                                    if meta.duration_sec > 0.0 {
                                        snap.duration_sec = meta.duration_sec;
                                    }
                                } else {
                                    snap.artwork_url = None;
                                    snap.audio_quality = None;
                                    if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                                        snap.title = t.to_string();
                                    }
                                    if let Some(ar) = incoming_artist.filter(|s| !s.is_empty())
                                    {
                                        snap.artist = ar.to_string();
                                    }
                                    if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                                        snap.album = al.to_string();
                                    }
                                }
                            }
                            snap.recompute_current_stream_specs();
                            changed = true;
                        }
                    }
                }
            }
            if !incoming_is_placeholder
                && snap.transition_from_pqi.is_none()
                && !snap.pending_play_tracks
            {
                let ep = snap.cmd_epoch.max(1);
                if snap.settled_play_epoch < ep {
                    snap.settled_play_epoch = ep;
                    changed = true;
                }
            }
        } else {
            if snap.transition_from_pqi.is_some()
                && (snap.cmd_in_flight || snap.pending_play_tracks)
            {
                // Reject `time`-only / `controls`-only packets from outgoing track while command/switch is in flight!
                return;
            }
            if scrubber_is_indet_pkt {
                snap.scrubber_indeterminate = true;
            }
            let incoming_is_placeholder = snap.is_unsettled_placeholder_metadata(
                np_aid.as_deref(),
                np_title,
                incoming_artist,
            );
            let settled_np_aid = (!incoming_is_placeholder)
                .then_some(np_aid.as_ref())
                .flatten();
            if !incoming_is_placeholder {
                if let Some(desc) = np_desc {
                    snap.current_descriptor = Some(desc);
                }
            }
            if mismatch_to_log.is_none() {
                if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                    np_aid.as_deref(),
                    np_cloud_id,
                    np_lib_id,
                    np_title,
                    incoming_artist,
                    None,
                    "playback_event_no_pqi",
                ) {
                    mismatch_to_log = Some(rec);
                    changed = true;
                }
            }
            snap.clear_skip_expectation_if_track_changed(
                None,
                settled_np_aid.map(String::as_str),
            );
            if let Some(aid) = settled_np_aid.filter(|_| snap.adam_id.is_none()) {
                snap.adam_id = Some(aid.clone());
                snap.recompute_current_stream_specs();
                changed = true;
            }
        }

        if let Some(lyrics_txt) = lyr_body.filter(|s| !s.trim().is_empty()) {
            let is_ttml = lyr_state.is_some_and(|st| st.eq_ignore_ascii_case("ttml"))
                || lyrics_txt.contains("<tt");
            let lyrics_np_aid = np_aid
                .as_ref()
                .filter(|id| {
                    !snap.is_unsettled_placeholder_metadata(
                        Some(id.as_str()),
                        np_title,
                        incoming_artist,
                    )
                })
                .cloned();
            if let Some(aid) = lyrics_np_aid.or_else(|| snap.adam_id.clone()) {
                snap.cache_lyrics_bounded(aid.clone(), lyrics_txt.to_string(), is_ttml);
                if let Some(req_id) = snap.requested_track_id.clone() {
                    if req_id != aid {
                        snap.cache_lyrics_bounded(req_id, lyrics_txt.to_string(), is_ttml);
                    }
                }
            }
        }

        // 2. Update `scrubberState` & `canBePositioned`
        // Disassembly `0xA0D889` & `0x2B683E`: `canBePositioned` is omitted from `time` when `false`!
        if let Some(sc) = scrubber_opt {
            snap.scrubber_indeterminate =
                sc.eq_ignore_ascii_case("indeterminate") || sc.eq_ignore_ascii_case("unknown");
            changed = true;
        }
        if let Some(cbp) = cbp_opt {
            snap.can_be_positioned = cbp;
            if cbp && scrubber_opt.is_none() {
                snap.scrubber_indeterminate = false;
            }
            changed = true;
        } else if time_d.is_some() {
            snap.can_be_positioned = false;
        }

        // 3. Determine playback status (`Playing` / `Paused` / `Stopped`) & onset readiness
        let mut next_status: Option<&'static str> = None;
        let cmd_starting = snap.cmd_in_flight || snap.pending_play_tracks;
        let optimistic_pause_active = is_optimistic_pause_active_atomic();
        if !optimistic_pause_active {
            snap.optimistic_pause_until = None;
        }
        let incoming_claims_playing = explicit_is_playing == Some(true)
            || play_btn_state.is_some_and(|pbs| pbs.eq_ignore_ascii_case("pause"));
        let suppressed_stale_playing = optimistic_pause_active && incoming_claims_playing;
        let is_authoritative_paused_pkt = explicit_is_playing == Some(false)
            || play_btn_state.is_some_and(|pbs| {
                pbs.eq_ignore_ascii_case("stop")
                    || (pbs.eq_ignore_ascii_case("play")
                        && !target_rate_opt.is_some_and(|tr| tr > 0.5))
            })
            || target_rate_opt.is_some_and(|tr| tr <= 0.01);

        if let Some(exp_play) = explicit_is_playing {
            if exp_play {
                if !optimistic_pause_active {
                    next_status = Some("Playing");
                    snap.play_btn_shows_pause = true;
                    snap.desired_playing = true;
                    snap.scrubber_indeterminate = false;
                }
            } else {
                next_status = Some("Paused");
                snap.play_btn_shows_pause = false;
                snap.desired_playing = false;
                snap.awaiting_audio_onset = false;
                snap.onset_playing_confirmed_at = None;
                clear_optimistic_pause_atomic();
                snap.optimistic_pause_until = None;
                snap.post_resume_resync_until = None;
            }
        } else if let Some(pbs) = play_btn_state {
            if pbs.eq_ignore_ascii_case("pause") {
                if !optimistic_pause_active {
                    next_status = Some("Playing");
                    snap.play_btn_shows_pause = true;
                    snap.desired_playing = true;
                    if scrubber_opt.is_none() {
                        snap.scrubber_indeterminate = false;
                    }
                }
            } else if pbs.eq_ignore_ascii_case("stop") {
                snap.play_btn_shows_pause = false;
                if !cmd_starting {
                    snap.desired_playing = false;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.scrubber_indeterminate = false;
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                    next_status = Some("Stopped");
                }
            } else if pbs.eq_ignore_ascii_case("play") {
                let was_confirmed_playing = snap.status == "Playing"
                    && !snap.awaiting_audio_onset
                    && !snap.scrubber_indeterminate;
                let rate_wants_play = target_rate_opt.is_some_and(|tr| tr > 0.5);
                if rate_wants_play {
                    if !optimistic_pause_active {
                        snap.desired_playing = true;
                        if !was_confirmed_playing {
                            snap.play_btn_shows_pause = false;
                            next_status = Some("Paused");
                        }
                    }
                } else if !cmd_starting {
                    snap.play_btn_shows_pause = false;
                    snap.desired_playing = false;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                    next_status = Some("Paused");
                }
            }
        } else if let Some(tr) = target_rate_opt {
            if tr <= 0.01 && !cmd_starting && !snap.awaiting_audio_onset {
                next_status = Some("Paused");
                snap.desired_playing = false;
                snap.play_btn_shows_pause = false;
                clear_optimistic_pause_atomic();
                snap.optimistic_pause_until = None;
                snap.post_resume_resync_until = None;
            } else if tr > 0.01 && !optimistic_pause_active {
                snap.desired_playing = true;
            }
        }

        // 4. Update `duration`
        if let Some(dur) = dur_opt {
            if dur > 0.0 {
                snap.duration_sec = dur;
                changed = true;
            }
        }

        // 5. Apply authoritative backend playback status + `currentTime` with bidirectional soft-PLL
        let cur_pos_before = snap.current_position_sec();
        if let Some(st_str) = next_status {
            snap.status = st_str.to_string();
            snap.active = st_str != "Stopped";
            if matches!(st_str, "Paused" | "Stopped") {
                clear_optimistic_pause_atomic();
                snap.optimistic_pause_until = None;
                snap.post_resume_resync_until = None;
            }
            changed = true;
        }
        let post_resume_resync_active = snap
            .post_resume_resync_until
            .is_some_and(|u| now_inst < u);
        if !post_resume_resync_active {
            snap.post_resume_resync_until = None;
        }

        let backend_playing_confirmed = !optimistic_pause_active
            && (explicit_is_playing == Some(true) || snap.play_btn_shows_pause)
            && !snap.scrubber_indeterminate;

        if let Some(t) = cur_time_opt {
            let suppress_zero = snap
                .pending_reload_seek
                .map(|target| target > 1.0 && t < 1.0)
                .unwrap_or(false);
            let stale_pre_seek = snap.status == "Playing"
                && snap.optimistic_seek_target.is_some_and(|(target, until)| {
                    (now_inst < until || snap.seeking_in_flight > 0)
                        && (t - target).abs() > 0.35
                });
            if snap.status != "Playing"
                || snap.optimistic_seek_target.is_some_and(|(target, until)| {
                    (now_inst >= until && snap.seeking_in_flight == 0)
                        || (t - target).abs() <= 0.35
                })
            {
                snap.optimistic_seek_target = None;
            }
            if !suppress_zero && !stale_pre_seek {
                if t < 2.5 {
                    if let Some(PendingPlaybackExpectation::SkipTrack {
                        action,
                        from_pos_sec,
                        saw_backend_restart_pos,
                        ..
                    }) = snap.pending_expectation.as_mut()
                    {
                        if action == "prev" && *from_pos_sec > 3.0 {
                            *saw_backend_restart_pos = true;
                        }
                    }
                }
                let scrubber_is_indet = scrubber_opt.is_some_and(|sc| {
                    sc.eq_ignore_ascii_case("indeterminate")
                        || sc.eq_ignore_ascii_case("unknown")
                });
                if scrubber_is_indet {
                    snap.onset_playing_confirmed_at = None;
                }
                let cbp_ready =
                    cbp_opt == Some(true) || (snap.can_be_positioned && scrubber_opt.is_none());
                let ready_signal = cbp_ready
                    || backend_playing_confirmed
                    || (!optimistic_pause_active && explicit_is_playing == Some(true));
                let onset_meter_ready = snap.audio_onset_watch_epoch != 0
                    && crate::audio_viz::has_amp_agent_audio_onset_since(
                        snap.audio_onset_watch_epoch,
                    );
                // While `awaiting_audio_onset == true` and `t <= 0.02`, do NOT falsely arm
                // wall-clock extrapolation (`anchor_instant`) solely because `cbp_ready` or
                // `playButtonState == "pause"` arrived before FairPlay/HLS actually started
                // rendering audio — hold cleanly at `0.0` until `t > 0.02`, real WASAPI audio
                // onset, or the safe fallback timeout after playing+positionable confirmation.
                let onset_fallback_ready = if snap.awaiting_audio_onset
                    && !scrubber_is_indet
                    && ready_signal
                    && (cbp_ready || backend_playing_confirmed)
                {
                    let first_confirmed =
                        *snap.onset_playing_confirmed_at.get_or_insert(now_inst);
                    now_inst.saturating_duration_since(first_confirmed)
                        >= AUDIO_ONSET_FALLBACK_TIMEOUT
                } else {
                    false
                };
                let time_confirms_onset = !scrubber_is_indet
                    && (t > AUDIO_ONSET_MIN_ADVANCE_SEC
                        || (!snap.awaiting_audio_onset && ready_signal)
                        || (ready_signal && (onset_meter_ready || onset_fallback_ready)));
                if time_confirms_onset {
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.scrubber_indeterminate = false;
                    if !optimistic_pause_active
                        && (snap.desired_playing
                            || snap.play_btn_shows_pause
                            || explicit_is_playing == Some(true))
                        && !matches!(next_status, Some("Paused") | Some("Stopped"))
                    {
                        snap.status = "Playing".to_string();
                        snap.active = true;
                        snap.play_btn_shows_pause = true;
                    }
                }
                let can_advance_on_time_event = snap.status == "Playing"
                    && !snap.awaiting_audio_onset
                    && !snap.scrubber_indeterminate;
                let effective_t = if can_advance_on_time_event && t > 0.02 {
                    t.max(0.0) + 0.018
                } else {
                    t.max(0.0)
                };
                if was_advancing
                    && can_advance_on_time_event
                    && !just_switched_pqi
                    && snap.seeking_in_flight == 0
                {
                    if let Some(next_pos) = compute_playing_pll_position(
                        cur_pos_before,
                        effective_t,
                        post_resume_resync_active,
                    ) {
                        snap.anchor_pos_sec = next_pos;
                        snap.anchor_instant = Some(now_inst);
                        changed = true;
                    }
                } else if snap.status != "Playing"
                    && !just_switched_pqi
                    && snap.seeking_in_flight == 0
                {
                    // Suppress ONLY stale in-flight `Playing` (or unconfirmed time-only)
                    // callbacks during the optimistic pause window; allow authoritative
                    // `Paused`/`Stopped` callbacks to settle `anchor_pos_sec` cleanly so
                    // pause/resume never accumulates clock drift!
                    let hold_frozen = snap.status != "Stopped"
                        && (suppressed_stale_playing
                            || (optimistic_pause_active && !is_authoritative_paused_pkt));
                    if hold_frozen {
                        let anchor_changed = snap.anchor_instant.is_some()
                            || (snap.anchor_pos_sec - cur_pos_before).abs() > 1e-6;
                        snap.anchor_pos_sec = cur_pos_before;
                        snap.anchor_instant = None;
                        if anchor_changed {
                            changed = true;
                        }
                    } else {
                        let anchor_changed = snap.anchor_instant.is_some()
                            || (snap.anchor_pos_sec - effective_t).abs() > 1e-6;
                        snap.anchor_pos_sec = effective_t;
                        snap.anchor_instant = None;
                        if anchor_changed {
                            changed = true;
                        }
                    }
                } else {
                    snap.anchor_pos_sec = effective_t;
                    snap.anchor_instant = can_advance_on_time_event.then_some(now_inst);
                    changed = true;
                }
            }
        } else if snap.status == "Playing" {
            if snap.awaiting_audio_onset && backend_playing_confirmed {
                let onset_meter_ready = snap.audio_onset_watch_epoch != 0
                    && crate::audio_viz::has_amp_agent_audio_onset_since(
                        snap.audio_onset_watch_epoch,
                    );
                let onset_fallback_ready = if snap.can_be_positioned {
                    let first_confirmed =
                        *snap.onset_playing_confirmed_at.get_or_insert(now_inst);
                    now_inst.saturating_duration_since(first_confirmed)
                        >= AUDIO_ONSET_FALLBACK_TIMEOUT
                } else {
                    false
                };
                if snap.anchor_pos_sec > AUDIO_ONSET_MIN_ADVANCE_SEC
                    || onset_meter_ready
                    || onset_fallback_ready
                {
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.anchor_instant = (snap.seeking_in_flight == 0).then_some(now_inst);
                    changed = true;
                }
            } else if !snap.awaiting_audio_onset
                && !snap.scrubber_indeterminate
                && !was_advancing
                && snap.seeking_in_flight == 0
            {
                snap.anchor_pos_sec = cur_pos_before;
                snap.anchor_instant = Some(now_inst);
                changed = true;
            }
        } else {
            // Paused or Stopped without explicit `currentTime`: freeze monotonic position cleanly
            snap.anchor_pos_sec = if snap.status == "Stopped" {
                0.0
            } else {
                cur_pos_before
            };
            snap.anchor_instant = None;
        }

        if let Some(sr) = sr_opt {
            if sr > 0 {
                snap.live_agent_sample_rate = Some(sr as u32);
                if let Some(bd) = bd_opt.filter(|&b| b >= 16 && b <= 32) {
                    snap.live_agent_bit_depth = Some(bd as u16);
                }
                if let Some(fmt) = fmt_opt {
                    snap.live_agent_format = Some(fmt.to_string());
                }
                let khz = (sr as f64) / 1000.0;
                let sr_text = if (khz.fract()).abs() < 0.01 {
                    format!("{:.0}kHz", khz)
                } else {
                    format!("{:.1}kHz", khz)
                };
                let is_aac = fmt_opt.is_some_and(|f| f.eq_ignore_ascii_case("aac"));
                snap.audio_quality = Some(if is_aac {
                    format!("AAC {sr_text}")
                } else {
                    let bd = bd_opt.unwrap_or(24);
                    format!("ALAC {bd}-bit / {sr_text}")
                });
                snap.recompute_current_stream_specs();
                changed = true;
            }
        }
    }
    if let Some(rec) = mismatch_to_log {
        log_playback_mismatch(&rec);
        changed = true;
    }
    if changed {
        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
        crate::audio_viz::wake_registered_ui_window();
    }
}

pub(in crate::am_agent::win) unsafe fn rust_to_hstring(s: &str) -> Result<HSTRING, String> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    let mut h: HSTRING = null_mut();
    let hr = WindowsCreateString(wide.as_ptr(), wide.len() as u32, &mut h);
    if hr < 0 {
        Err(format!("WindowsCreateString 失败: 0x{:08X}", hr as u32))
    } else {
        Ok(h)
    }
}

pub(in crate::am_agent::win) unsafe fn hstring_to_rust(h: HSTRING) -> String {
    if h.is_null() {
        return String::new();
    }
    let mut len: u32 = 0;
    let ptr = WindowsGetStringRawBuffer(h, &mut len);
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let slice = std::slice::from_raw_parts(ptr, len as usize);
    String::from_utf16_lossy(slice)
}

pub(in crate::am_agent::win) unsafe fn await_async_hstring(op: *mut c_void, timeout_ms: u64) -> Result<String, String> {
    if op.is_null() {
        return Err("IAsyncOperation_HSTRING 为空".to_string());
    }
    let unk_vtbl = *(op as *const *const unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT);
    let qi_fn = *unk_vtbl;
    let release_fn: unsafe extern "system" fn(*mut c_void) -> ULONG =
        std::mem::transmute(*(unk_vtbl.add(2)));

    let mut async_info: *mut c_void = null_mut();
    let hr = qi_fn(op, &IID_IASYNC_INFO, &mut async_info);
    if hr < 0 || async_info.is_null() {
        release_fn(op);
        return Err(format!("QueryInterface(IAsyncInfo) 失败: 0x{:08X}", hr as u32));
    }

    let ai_vtbl = *(async_info as *const *const *const c_void);
    let get_status_fn: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
        std::mem::transmute(*(ai_vtbl.add(7)));
    let close_fn: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        std::mem::transmute(*(ai_vtbl.add(10)));
    let ai_release_fn: unsafe extern "system" fn(*mut c_void) -> ULONG =
        std::mem::transmute(*(ai_vtbl.add(2)));

    let start = Instant::now();
    let mut status: i32 = 0;
    loop {
        let s_hr = get_status_fn(async_info, &mut status);
        if s_hr < 0 || status != 0 {
            break;
        }
        if start.elapsed() > Duration::from_millis(timeout_ms) {
            let _ = close_fn(async_info);
            ai_release_fn(async_info);
            release_fn(op);
            return Err("等待 AMPLibraryAgent 异步命令超时".to_string());
        }
        std::thread::sleep(Duration::from_millis(12));
    }

    let mut output = String::new();
    if status == 1 {
        let op_vtbl = *(op as *const *const *const c_void);
        let get_results_fn: unsafe extern "system" fn(*mut c_void, *mut HSTRING) -> HRESULT =
            std::mem::transmute(*(op_vtbl.add(8)));
        let mut h_res: HSTRING = null_mut();
        let r_hr = get_results_fn(op, &mut h_res);
        if r_hr >= 0 && !h_res.is_null() {
            output = hstring_to_rust(h_res);
            let _ = WindowsDeleteString(h_res);
        }
    }

    let _ = close_fn(async_info);
    ai_release_fn(async_info);
    release_fn(op);

    if status == 1 {
        Ok(output)
    } else {
        Err(format!("AMPLibraryAgent 异步状态异常: status={status}"))
    }
}

pub(in crate::am_agent::win) fn ensure_amp_proxy_dll() -> Result<std::path::PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(dir) = exe_path.parent() {
            candidates.push(dir.join("amp_proxy.dll"));
        }
    }
    candidates.push(std::env::temp_dir().join("am_light_amp_proxy.dll"));

    for dll_path in &candidates {
        let needs_write = match fs::metadata(dll_path) {
            Ok(m) => m.len() != AMP_PROXY_DLL_BYTES.len() as u64,
            Err(_) => true,
        };
        if !needs_write || fs::write(dll_path, AMP_PROXY_DLL_BYTES).is_ok() {
            if dll_path.exists() {
                return Ok(dll_path.clone());
            }
        }
    }
    Err("释放 amp_proxy.dll 失败".to_string())
}

/// RAII COM MTA guard that balances every successful `CoInitializeEx` (`S_OK` / `S_FALSE`)
/// with `CoUninitialize` on Drop, eliminating COM initialization refcount leaks on worker threads.
pub(in crate::am_agent::win) struct ComGuard {
    pub(in crate::am_agent::win) should_uninit: bool,
}

impl ComGuard {
    pub(in crate::am_agent::win) unsafe fn init_mta() -> Self {
        let hr = CoInitializeEx(null_mut(), 0); // COINIT_MULTITHREADED = 0
        Self {
            should_uninit: hr == 0 || hr == 1,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub(in crate::am_agent::win) static COM_SEC_ONCE: Once = Once::new();
pub(in crate::am_agent::win) static COM_SEC_HR: AtomicI32 = AtomicI32::new(i32::MIN);

pub fn init_process_com_security() -> i32 {
    unsafe {
        COM_SEC_ONCE.call_once(|| {
            // NULL security descriptor + RPC_C_AUTHN_LEVEL_NONE disables DCOM ACL rejection
            // for reverse callbacks from MSIX AppContainer `AMPLibraryAgent.exe`.
            let mut hr = CoInitializeSecurity(
                null_mut(),
                -1,
                null_mut(),
                null_mut(),
                1, // RPC_C_AUTHN_LEVEL_NONE
                2, // RPC_C_IMP_LEVEL_IDENTIFY
                null_mut(),
                0, // EOAC_NONE
                null_mut(),
            );
            if hr == 0x8004_01F0u32 as i32 {
                let _com_guard = ComGuard::init_mta();
                hr = CoInitializeSecurity(
                    null_mut(),
                    -1,
                    null_mut(),
                    null_mut(),
                    1, // RPC_C_AUTHN_LEVEL_NONE
                    2, // RPC_C_IMP_LEVEL_IDENTIFY
                    null_mut(),
                    0,
                    null_mut(),
                );
            }
            if hr == 0x8001_0119u32 as i32 {
                hr = 0;
            }
            COM_SEC_HR.store(hr, Ordering::Release);
        });
        COM_SEC_HR.load(Ordering::Acquire)
    }
}

pub fn com_security_init_hr() -> i32 {
    COM_SEC_HR.load(Ordering::Acquire)
}

pub fn playback_event_count() -> u64 {
    PB_EVENT_COUNT.load(Ordering::Relaxed)
}

pub fn playback_reg_diagnostics() -> (i32, i32, u64) {
    let hrs = LAST_PB_REG_HRS.load(Ordering::Acquire);
    let toks = LAST_PB_REG_TOKS.load(Ordering::Acquire);
    ((hrs >> 32) as u32 as i32, (hrs & 0xFFFF_FFFF) as u32 as i32, toks)
}

pub fn query_playback_delegate_iid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> i32 {
    unsafe {
        let iid = GUID {
            data1,
            data2,
            data3,
            data4,
        };
        let mut out: *mut c_void = null_mut();
        let hr = pb_qi(&raw mut PB_DELEGATE, &iid, &mut out);
        if hr >= 0 && !out.is_null() {
            let _ = pb_release(&raw mut PB_DELEGATE);
        }
        hr
    }
}

pub fn dispatch_playback_event_plist(plist: &PlistValue) {
    PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
    handle_incoming_playback_event(plist);
}

#[must_use]
pub(in crate::am_agent::win) unsafe fn init_com_and_security() -> ComGuard {
    let guard = ComGuard::init_mta();
    let _ = init_process_com_security();
    guard
}

pub fn list_matching_pids(exe_name_lower: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(0x0000_0002 /* TH32CS_SNAPPROCESS */, 0);
        if snap.is_null() || (snap as isize) == -1 {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dw_size = size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let end = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..end]);
                if name.eq_ignore_ascii_case(exe_name_lower) {
                    pids.push(entry.th32_process_id);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    pids
}

unsafe extern "system" fn close_window_for_pid_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
    let target_pid = lparam as u32;
    let mut wnd_pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut wnd_pid);
    if wnd_pid == target_pid {
        let _ = PostMessageW(hwnd, 0x0010 /* WM_CLOSE */, 0, 0);
    }
    1
}

pub fn close_apple_music_frontend_if_running() {
    let pids = list_matching_pids("AppleMusic.exe");
    if pids.is_empty() {
        return;
    }
    unsafe {
        for &pid in &pids {
            let _ = EnumWindows(close_window_for_pid_proc, pid as isize);
        }
    }
    std::thread::sleep(Duration::from_millis(280));
    let remaining = list_matching_pids("AppleMusic.exe");
    unsafe {
        for pid in remaining {
            let h = OpenProcess(0x0001 /* PROCESS_TERMINATE */, 0, pid);
            if !h.is_null() {
                let _ = TerminateProcess(h, 0);
                let _ = CloseHandle(h);
            }
        }
    }
    if !pids.is_empty() {
        std::thread::sleep(Duration::from_millis(180));
    }
}

pub(in crate::am_agent::win) struct FindAppWindowCtx {
    pub(in crate::am_agent::win) target_pid: u32,
    pub(in crate::am_agent::win) visible_hwnd: *mut c_void,
    pub(in crate::am_agent::win) hidden_hwnd: *mut c_void,
}

unsafe extern "system" fn find_app_window_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
    let ctx = &mut *(lparam as *mut FindAppWindowCtx);
    let mut wnd_pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut wnd_pid);
    if wnd_pid == ctx.target_pid {
        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32);
        if cls_len > 0 {
            let cls_name = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
            if cls_name == "AMLightNativeWindowClass" {
                if IsWindowVisible(hwnd) != 0 {
                    ctx.visible_hwnd = hwnd;
                    return 0;
                } else if ctx.hidden_hwnd.is_null() {
                    ctx.hidden_hwnd = hwnd;
                }
            }
        }
    }
    1
}

pub fn ensure_single_ui_instance_or_focus() -> bool {
    unsafe {
        let my_pid = GetCurrentProcessId();
        let exe_name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "AM-Light.exe".to_string());

        let mut killed_zombie = false;
        for pid in list_matching_pids(&exe_name) {
            if pid == my_pid {
                continue;
            }
            let mut ctx = FindAppWindowCtx {
                target_pid: pid,
                visible_hwnd: null_mut(),
                hidden_hwnd: null_mut(),
            };
            let _ = EnumWindows(
                find_app_window_proc,
                (&mut ctx as *mut FindAppWindowCtx) as isize,
            );
            let target_hwnd = if !ctx.visible_hwnd.is_null() {
                ctx.visible_hwnd
            } else {
                ctx.hidden_hwnd
            };
            if !target_hwnd.is_null() {
                let _ = ShowWindow(target_hwnd, 5 /* SW_SHOW */);
                if IsIconic(target_hwnd) != 0 {
                    let _ = ShowWindow(target_hwnd, 9 /* SW_RESTORE */);
                }
                let _ = SetForegroundWindow(target_hwnd);
                let _ = PostMessageW(
                    target_hwnd,
                    crate::app_ui::WM_APP_TRAY_RESTORE_WINDOW,
                    0,
                    0,
                );
                return false;
            } else {
                let h = OpenProcess(0x0001 /* PROCESS_TERMINATE */, 0, pid);
                if !h.is_null() {
                    let _ = TerminateProcess(h, 0);
                    let _ = CloseHandle(h);
                    killed_zombie = true;
                }
            }
        }
        if killed_zombie {
            std::thread::sleep(Duration::from_millis(380));
        }
        true
    }
}

pub fn show_fatal_error_dialog(msg: &str) {
    unsafe {
        let mut text_w: Vec<u16> = msg.encode_utf16().collect();
        text_w.push(0);
        let mut title_w: Vec<u16> = "AM Light 启动异常".encode_utf16().collect();
        title_w.push(0);
        let _ = MessageBoxW(null_mut(), text_w.as_ptr(), title_w.as_ptr(), 0x10 /* MB_ICONERROR */);
    }
}

mod com_worker;
mod session;

use com_worker::*;
use session::*;

fn send_to_worker(cmd: WorkerCmd) -> Result<(), String> {
    let (gen1, tx1) = get_worker_sender_with_gen()?;
    match tx1.send(cmd) {
        Ok(()) => Ok(()),
        Err(mpsc::SendError(cmd_back)) => {
            crate::logger::warn(
                "AMAgent",
                "播放服务工作线程通道已失效，正在自动清理并重建工作线程",
            );
            clear_worker_tx_if_gen(gen1);
            let (_gen2, tx2) = get_worker_sender_with_gen()?;
            tx2.send(cmd_back)
                .map_err(|_| "播放服务工作线程已停止".to_string())
        }
    }
}

pub fn is_agent_active() -> bool {
    match SHARED.try_read() {
        Ok(s) => {
            LAST_KNOWN_ACTIVE.store(s.active, Ordering::Release);
            s.active
        }
        Err(TryLockError::WouldBlock) => LAST_KNOWN_ACTIVE.load(Ordering::Acquire),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("is_agent_active");
            let active = p.into_inner().active;
            LAST_KNOWN_ACTIVE.store(active, Ordering::Release);
            active
        }
    }
}

pub fn is_agent_connected() -> bool {
    match SHARED.try_read() {
        Ok(s) => {
            LAST_KNOWN_CONNECTED.store(s.connected, Ordering::Release);
            s.connected
        }
        Err(TryLockError::WouldBlock) => LAST_KNOWN_CONNECTED.load(Ordering::Acquire),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("is_agent_connected");
            let connected = p.into_inner().connected;
            LAST_KNOWN_CONNECTED.store(connected, Ordering::Release);
            connected
        }
    }
}

pub fn get_playback_state() -> SmtcState {
    match SHARED.try_read() {
        Ok(s) => {
            LAST_KNOWN_ACTIVE.store(s.active, Ordering::Release);
            LAST_KNOWN_CONNECTED.store(s.connected, Ordering::Release);
            let state = s.to_smtc_state();
            TL_PLAYBACK_STATE_CACHE.with(|c| *c.borrow_mut() = state.clone());
            state
        }
        Err(TryLockError::WouldBlock) => {
            TL_PLAYBACK_STATE_CACHE.with(|c| c.borrow().clone())
        }
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("get_playback_state");
            let s = p.into_inner();
            let state = s.to_smtc_state();
            TL_PLAYBACK_STATE_CACHE.with(|c| *c.borrow_mut() = state.clone());
            state
        }
    }
}

pub fn get_agent_status() -> AgentStatus {
    let apple_music_ui_running = !list_matching_pids("AppleMusic.exe").is_empty();
    let live_agent_pid = list_matching_pids("AMPLibraryAgent.exe").into_iter().next();
    match SHARED.try_read() {
        Ok(snap) => {
            LAST_KNOWN_CONNECTED.store(snap.connected, Ordering::Release);
            let cached = (
                snap.connected,
                snap.agent_pid,
                snap.client_id,
                snap.state_code,
                snap.volume,
            );
            TL_AGENT_STATUS_SNAP.with(|c| *c.borrow_mut() = cached);
            AgentStatus {
                connected: snap.connected,
                agent_pid: snap.agent_pid.or(live_agent_pid),
                apple_music_ui_running,
                client_id: snap.client_id,
                state_code: snap.state_code,
                volume: snap.volume,
            }
        }
        Err(TryLockError::WouldBlock) => {
            let (connected, agent_pid, client_id, state_code, volume) =
                TL_AGENT_STATUS_SNAP.with(|c| *c.borrow());
            AgentStatus {
                connected,
                agent_pid: agent_pid.or(live_agent_pid),
                apple_music_ui_running,
                client_id,
                state_code,
                volume,
            }
        }
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("get_agent_status");
            let snap = p.into_inner();
            let cached = (
                snap.connected,
                snap.agent_pid,
                snap.client_id,
                snap.state_code,
                snap.volume,
            );
            TL_AGENT_STATUS_SNAP.with(|c| *c.borrow_mut() = cached);
            AgentStatus {
                connected: snap.connected,
                agent_pid: snap.agent_pid.or(live_agent_pid),
                apple_music_ui_running,
                client_id: snap.client_id,
                state_code: snap.state_code,
                volume: snap.volume,
            }
        }
    }
}

pub fn ensure_agent_connected() -> Result<AgentStatus, String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::EnsureConnected { reply: r_tx })?;
    r_rx.recv_timeout(Duration::from_secs(25))
        .map_err(|_| "初始化 AMPLibraryAgent 超时".to_string())?
}

pub fn get_audio_prefs(connect_if_needed: bool) -> Result<AudioPrefs, String> {
    if !connect_if_needed && !is_agent_connected() {
        return Ok(SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default());
    }
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::GetPrefs { reply: r_tx })?;
    r_rx.recv_timeout(Duration::from_secs(20))
        .map_err(|_| "读取音质配置超时".to_string())?
}

pub fn set_audio_prefs(prefs: AudioPrefs) -> Result<AudioPrefs, String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::SetPrefs {
        prefs,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(20))
        .map_err(|_| "保存音质配置超时".to_string())?
}

pub fn control_downloads_queue(pause: bool) -> Result<(), String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::DownloadQueueAction {
        pause,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| "控制离线下载队列超时".to_string())?
}

pub fn play_tracks(
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
) -> Result<SmtcState, String> {
    let _guard = enter_play_cmd_in_flight();
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::PlayTracks {
        tracks,
        start_index,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(25))
        .map_err(|_| "发送播放指令超时".to_string())?
}

pub fn queue_next_track(track: AgentTrackInput) -> Result<SmtcState, String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::QueueNext { track, reply: r_tx })?;
    r_rx.recv_timeout(Duration::from_secs(25))
        .map_err(|_| "发送下一首播放指令超时".to_string())?
}

pub fn set_shuffle_mode(enabled: bool) -> Result<SmtcState, String> {
    set_desired_shuffle(enabled);
    control("shuffle", Some(if enabled { 1.0 } else { 0.0 }))
}

pub fn set_repeat_mode(mode: RepeatMode) -> Result<SmtcState, String> {
    set_desired_repeat_mode(mode);
    control("repeat", Some(mode.to_u8() as f64))
}

pub fn control(action: &str, value: Option<f64>) -> Result<SmtcState, String> {
    validate_control_value(action, value)?;
    // Fast-path disconnected/idle checks so idle clicks never wake/spawn `AMPLibraryAgent`
    // or kill `AppleMusic.exe`.
    let (connected, active, has_queue) = match SHARED.read() {
        Ok(s) => (s.connected, s.active, !s.queue_tracks.is_empty()),
        Err(p) => {
            report_shared_poison_once("control::preflight");
            let s = p.into_inner();
            (s.connected, s.active, !s.queue_tracks.is_empty())
        }
    };
    if !connected {
        match decide_idle_control(action, false, active, has_queue) {
            IdleControlDecision::NoOpReturnState => {
                return Ok(get_playback_state());
            }
            IdleControlDecision::UpdateLocalVolumeOnly => {
                let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                match SHARED.write() {
                    Ok(mut snap) => snap.volume = vol,
                    Err(p) => {
                        report_shared_poison_once("control::local_volume");
                        p.into_inner().volume = vol;
                    }
                }
                bump_state_seq();
                return Ok(get_playback_state());
            }
            IdleControlDecision::Proceed => {}
        }
    }
    let _guard = matches!(action, "next" | "prev").then(enter_play_cmd_in_flight);
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::Control {
        action: action.to_string(),
        value,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| "执行播放控制指令超时".to_string())?
}

/// Immediately freezes the lock-free playhead anchor on the UI thread when the user pauses,
/// preventing 60-240Hz `get_live_agent_playhead_ext` frames from advancing ahead of the
/// actual pause timestamp and suppressing stale in-flight `Playing` COM callbacks during
/// the ~550ms async pause IPC window.
pub fn notify_optimistic_pause() {
    let mut bumped = false;
    match SHARED.try_write() {
        Ok(mut snap) => {
            if snap.active && snap.status == "Playing" {
                let frozen = snap.current_position_sec();
                snap.anchor_pos_sec = frozen;
                snap.anchor_instant = None;
                snap.status = "Paused".to_string();
                snap.desired_playing = false;
                snap.play_btn_shows_pause = false;
                snap.post_resume_resync_until = None;
                arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                snap.optimistic_pause_until =
                    Some(Instant::now() + Duration::from_millis(OPTIMISTIC_PAUSE_WINDOW_MS));
                bumped = true;
            }
        }
        Err(TryLockError::WouldBlock) => {
            if LAST_KNOWN_ACTIVE.load(Ordering::Acquire) {
                arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
            }
        }
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("notify_optimistic_pause");
            let mut snap = p.into_inner();
            if snap.active && snap.status == "Playing" {
                let frozen = snap.current_position_sec();
                snap.anchor_pos_sec = frozen;
                snap.anchor_instant = None;
                snap.status = "Paused".to_string();
                snap.desired_playing = false;
                snap.play_btn_shows_pause = false;
                snap.post_resume_resync_until = None;
                arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                snap.optimistic_pause_until =
                    Some(Instant::now() + Duration::from_millis(OPTIMISTIC_PAUSE_WINDOW_MS));
                bumped = true;
            }
        }
    }
    if bumped {
        bump_state_seq();
    }
}

pub fn clear_optimistic_pause() {
    // Lock-free atomic clear guarantees rapid Pause->Play NEVER drops the clear under SHARED contention!
    clear_optimistic_pause_atomic();
    match SHARED.try_write() {
        Ok(mut snap) => {
            snap.optimistic_pause_until = None;
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("clear_optimistic_pause");
            p.into_inner().optimistic_pause_until = None;
        }
    }
}

pub fn save_agent_log(folder: &str, filename: &str) -> Result<String, String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::SaveAgentLog {
        folder: folder.to_string(),
        filename: filename.to_string(),
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(12))
        .map_err(|_| "导出诊断日志超时".to_string())?
}

/// Queries official Apple Music store TTML syllable-synced lyrics directly via `AMPLibraryAgent`
/// Command 5023 (`GetLyrics` -> `bag://musicSubscription/ttmlLyrics`) using the user's native
/// signed-in desktop Apple Music session — works with ZERO manual `Media-User-Token`!
pub fn get_store_lyrics_via_agent(
    adam_id: &str,
    connect_if_needed: bool,
) -> Result<Option<(String, bool)>, String> {
    let clean_id = adam_id.trim();
    if clean_id.is_empty() {
        return Ok(None);
    }
    let check_cache = || -> Option<(String, bool)> {
        SHARED.read().ok().and_then(|s| {
            s.agent_lyrics_cache.get(clean_id).cloned().or_else(|| {
                if s.requested_track_id.as_deref() == Some(clean_id) {
                    s.adam_id
                        .as_ref()
                        .and_then(|aid| s.agent_lyrics_cache.get(aid).cloned())
                } else {
                    None
                }
            })
        })
    };
    if let Some(hit) = check_cache() {
        return Ok(Some(hit));
    }

    let is_numeric_aid = clean_id.bytes().all(|b| b.is_ascii_digit());
    let recent_play_intent = || -> bool {
        let last_ms = LAST_PLAY_INTENT_MS.load(Ordering::Acquire);
        last_ms > 0 && mono_ms_now().saturating_sub(last_ms) < 2_200
    };
    let play_in_flight =
        || PLAY_CMD_IN_FLIGHT_COUNT.load(Ordering::Acquire) > 0 || recent_play_intent();

    if !connect_if_needed && !is_agent_connected() && !play_in_flight() {
        return Ok(None);
    }

    // Wait up to 850ms when cold-start `PlayTracks` is connecting or resolving an `i.xxxx` descriptor
    // so `GetLyrics` never races ahead of `PlayTracks` or hangs UI lyrics startup!
    let wait_start = Instant::now();
    while wait_start.elapsed() < Duration::from_millis(850) {
        if let Some(hit) = check_cache() {
            return Ok(Some(hit));
        }
        let connected = is_agent_connected();
        let in_flight = PLAY_CMD_IN_FLIGHT_COUNT.load(Ordering::Acquire) > 0;
        if is_numeric_aid {
            if connected && !in_flight {
                break;
            }
            if !in_flight && !recent_play_intent() {
                break;
            }
        } else {
            let has_active_desc = SHARED
                .read()
                .ok()
                .is_some_and(|s| s.active && (s.current_descriptor.is_some() || s.adam_id.as_deref().is_some_and(|a| a.bytes().all(|b| b.is_ascii_digit()))));
            if connected && has_active_desc && !in_flight {
                break;
            }
            if !in_flight && !recent_play_intent() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(35));
    }

    if let Some(hit) = check_cache() {
        return Ok(Some(hit));
    }
    if !connect_if_needed && !is_agent_connected() {
        return Ok(None);
    }
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::GetLyrics {
        adam_id: clean_id.to_string(),
        connect_if_needed,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(9))
        .map_err(|_| "获取 Apple Music 歌词超时".to_string())?
}

pub fn inspect_and_log_command_table(
    connect_if_needed: bool,
) -> Result<crate::amp_compat::AmpCompatReport, String> {
    if !connect_if_needed && !is_agent_connected() {
        let (report, full_cmds) = crate::amp_compat::resolve_compat_report_for_pid(None);
        if let Ok(mut snap) = SHARED.write() {
            snap.compat_report = Some(report.clone());
        }
        crate::amp_compat::dump_command_table_to_log(&report, full_cmds.as_ref());
        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
        return Ok(report);
    }
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::InspectCommandTable {
        connect_if_needed,
        reply: r_tx,
    })?;
    r_rx.recv_timeout(Duration::from_secs(25))
        .map_err(|_| "检测 AMPLibraryAgent 命令表超时".to_string())?
}

pub fn disconnect_agent() -> Result<(), String> {
    let maybe_tx = {
        let guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
            report_worker_tx_poison_once("disconnect_agent");
            poisoned.into_inner()
        });
        guard.clone()
    };
    let Some((worker_gen, tx)) = maybe_tx else {
        return Ok(());
    };
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    if tx.send(WorkerCmd::Disconnect { reply: r_tx }).is_ok() {
        let _ = r_rx.recv_timeout(Duration::from_secs(5));
    } else {
        clear_worker_tx_if_gen(worker_gen);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn test_query_live_queue_sections(
) -> Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String> {
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    send_to_worker(WorkerCmd::QueryLiveQueueSections { reply: r_tx })?;
    r_rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "查询实时播放队列超时".to_string())?
}

#[cfg(test)]
pub(super) fn live_resolve_cloud_library_items_readonly(
    items: &[(&str, Option<&str>)],
) -> Result<(Option<u64>, HashMap<String, String>), String> {
    unsafe {
        let _com_guard = init_com_and_security();
        let mut sess = AgentSession::connect()?;
        let dbid = sess.library_dbid;
        let resolved = sess.resolve_cloud_library_item_ids(items);
        sess.shutdown();
        Ok((dbid, resolved))
    }
}

#[cfg(test)]
#[derive(Debug)]
#[allow(dead_code)]
pub(super) struct LiveQueueItemSnapshot {
    pub section_kind: String,
    pub pqi_id: Option<u64>,
    pub line1: String,
    pub line2: String,
    pub primary_id: Option<String>,
    pub cloud_id: Option<String>,
    pub library_item_id: Option<String>,
}

#[cfg(test)]
#[derive(Debug)]
pub(super) struct LivePlayVerifyStep {
    pub requested_id: String,
    pub resolved_library_item_id: Option<String>,
    pub play_err: i64,
    pub queue_later_errs: Vec<(&'static str, usize, i64)>,
    pub current: Option<LiveQueueItemSnapshot>,
    pub up_next: Vec<LiveQueueItemSnapshot>,
}

#[cfg(test)]
fn parse_live_queue_item(section_kind: &str, item: &PlistValue) -> LiveQueueItemSnapshot {
    let pqi_id = item.get("pqiID").and_then(PlistValue::as_u64);
    let line1 = item
        .get("line1")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .to_string();
    let line2 = item
        .get("line2")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .to_string();
    let ids = extract_track_identities_from_desc(item.get("descriptor"));
    LiveQueueItemSnapshot {
        section_kind: section_kind.to_string(),
        pqi_id,
        line1,
        line2,
        primary_id: ids.primary_id,
        cloud_id: ids.cloud_universal_id,
        library_item_id: ids.library_item_id,
    }
}

#[cfg(test)]
unsafe fn query_live_queue_sections(
    sess: &mut AgentSession,
) -> Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String> {
    let resp = sess.exec_playback_cmd(sess.cmds.get_play_queue_state, None)?;
    let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
    if err != 0 {
        return Err(format!("GetPlayQueueState 返回 err={err}"));
    }
    let mut current = None;
    let mut up_next = Vec::new();
    if let Some(sections) = resp
        .get("responseDict")
        .and_then(|d| d.get("Sections"))
        .and_then(PlistValue::as_array)
    {
        for sec in sections {
            let kind = sec.get("kind").and_then(PlistValue::as_str).unwrap_or("");
            let items = sec
                .get("items")
                .and_then(PlistValue::as_array)
                .unwrap_or(&[]);
            if kind == "current" {
                current = items.first().map(|it| parse_live_queue_item(kind, it));
            } else if matches!(
                kind,
                "manual" | "main" | "upNext" | "next" | "queued" | "upcoming"
            ) {
                up_next.extend(items.iter().map(|it| parse_live_queue_item(kind, it)));
            }
        }
    }
    Ok((current, up_next))
}

#[cfg(test)]
pub(super) fn live_play_uploaded_cloud_library_verify(
    tracks: &[AgentTrackInput],
    steps: &[(usize, &str)],
) -> Result<Vec<LivePlayVerifyStep>, String> {
    struct SilentSessionGuard {
        sess: Option<AgentSession>,
        prev_vol: f64,
    }
    impl Drop for SilentSessionGuard {
        fn drop(&mut self) {
            unsafe {
                if let Some(mut sess) = self.sess.take() {
                    let _ = sess.exec_playback_cmd(sess.cmds.stop, None);
                    let _ = sess.exec_playback_cmd(
                        sess.cmds.set_volume,
                        Some(PlistValue::dict([(
                            "volume",
                            PlistValue::Real(self.prev_vol.clamp(0.0, 1.0)),
                        )])),
                    );
                    sess.shutdown();
                }
            }
            set_saved_volume(self.prev_vol);
        }
    }

    unsafe {
        let _com_guard = init_com_and_security();
        let prev_vol = get_saved_volume();
        // Mute BEFORE connect so `AgentSession::connect()` sets 0.0 immediately!
        set_saved_volume(0.0);
        let mut guard = SilentSessionGuard {
            sess: Some(AgentSession::connect()?),
            prev_vol,
        };
        let sess = guard.sess.as_mut().expect("session present");
        let vol_resp = sess.exec_playback_cmd(
            sess.cmds.set_volume,
            Some(PlistValue::dict([("volume", PlistValue::Real(0.0))])),
        )?;
        let vol_err = vol_resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if vol_err != 0 {
            return Err(format!("SetVolume(0.0) 返回 err={vol_err}"));
        }

        let mut results = Vec::with_capacity(steps.len());
        for &(start_idx, expected_title_substr) in steps {
            let target = &tracks[start_idx];
            let step_epoch = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
            if let Ok(mut snap) = SHARED.write() {
                snap.transition_from_pqi = snap.pqi_id;
                snap.pending_play_tracks = true;
                snap.cmd_epoch = step_epoch;
                snap.resolved_epoch = 0;
                snap.settled_play_epoch = 0;
                snap.active = true;
                snap.status = "Paused".to_string();
                snap.requested_track_id = Some(target.id.clone());
                snap.requested_library_item_id = None;
                snap.adam_id = Some(target.effective_adam_id());
                snap.title = target.name.clone();
                snap.track_started_at = Some(Instant::now());
            }
            let started = sess
                .start_or_queue_tracks_window(tracks, start_idx, "play", step_epoch, |lib_id| {
                    if let Ok(mut snap) = SHARED.write() {
                        snap.requested_library_item_id = Some(lib_id.to_string());
                    }
                })
                .map_err(LibraryResolveError::into_message)?;
            let play_err = started
                .response
                .get("err")
                .and_then(PlistValue::as_i64)
                .unwrap_or(0);
            let expected_lib_id = started.chosen_library_item_id.clone();

            let mut queue_later_errs = Vec::new();
            let deadline = Instant::now() + Duration::from_millis(3200);
            let mut latest_cur = None;
            let mut latest_up_next = Vec::new();
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(180));
                let _ = sess.sync_queue_state();
                queue_later_errs.extend(sess.try_flush_pending_queue_later());
                let (cur, up_next) = query_live_queue_sections(sess)?;
                let matched_cur = cur.as_ref().is_some_and(|c| {
                    let title_ok = !expected_title_substr.is_empty()
                        && c.line1
                            .to_lowercase()
                            .contains(&expected_title_substr.to_lowercase());
                    let lid_ok = expected_lib_id
                        .as_deref()
                        .is_some_and(|el| c.library_item_id.as_deref() == Some(el));
                    let cid_ok = c.cloud_id.as_deref() == Some(target.id.trim());
                    !is_transient_playback_placeholder_title(&c.line1)
                        && (title_ok || lid_ok || cid_ok)
                });
                let expect_up_next = start_idx + 1 < tracks.len();
                latest_cur = cur;
                latest_up_next = up_next;
                if matched_cur
                    && !sess.has_pending_queue_later()
                    && (!expect_up_next || !latest_up_next.is_empty())
                {
                    break;
                }
            }

            results.push(LivePlayVerifyStep {
                requested_id: target.id.clone(),
                resolved_library_item_id: expected_lib_id,
                play_err,
                queue_later_errs,
                current: latest_cur,
                up_next: latest_up_next,
            });
        }

        // Explicit Stop + volume restore + disconnect via guard Drop
        drop(guard);
        Ok(results)
    }
}
