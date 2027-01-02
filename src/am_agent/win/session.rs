use super::*;

pub(in crate::am_agent::win) enum WorkerCmd {
    PlayTracks {
        tracks: Vec<AgentTrackInput>,
        start_index: usize,
        reply: mpsc::SyncSender<Result<SmtcState, String>>,
    },
    JumpQueueIndex {
        index: usize,
        reply: mpsc::SyncSender<Result<SmtcState, String>>,
    },
    QueueNext {
        track: AgentTrackInput,
        reply: mpsc::SyncSender<Result<SmtcState, String>>,
    },
    Control {
        action: String,
        value: Option<f64>,
        reply: mpsc::SyncSender<Result<SmtcState, String>>,
    },
    EnsureConnected {
        reply: mpsc::SyncSender<Result<AgentStatus, String>>,
    },
    GetPrefs {
        reply: mpsc::SyncSender<Result<AudioPrefs, String>>,
    },
    SetPrefs {
        prefs: AudioPrefs,
        reply: mpsc::SyncSender<Result<AudioPrefs, String>>,
    },
    DownloadQueueAction {
        pause: bool,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    SaveAgentLog {
        folder: String,
        filename: String,
        reply: mpsc::SyncSender<Result<String, String>>,
    },
    GetLyrics {
        adam_id: String,
        connect_if_needed: bool,
        reply: mpsc::SyncSender<Result<Option<(String, bool)>, String>>,
    },
    InspectCommandTable {
        connect_if_needed: bool,
        reply: mpsc::SyncSender<Result<crate::amp_compat::AmpCompatReport, String>>,
    },
    Disconnect {
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    #[cfg(test)]
    QueryLiveQueueSections {
        reply: mpsc::SyncSender<
            Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String>,
        >,
    },
}

pub(in crate::am_agent::win) fn plist_bool_or(dict: &PlistValue, key: &str, default: bool) -> bool {
    dict.get(key)
        .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
        .unwrap_or(default)
}

pub(in crate::am_agent::win) fn plist_i64_or(dict: &PlistValue, key: &str, default: i64) -> i64 {
    dict.get(key).and_then(PlistValue::as_i64).unwrap_or(default)
}

pub(in crate::am_agent::win) struct LiveQueueSnapshot {
    pub(in crate::am_agent::win) current: Option<AgentTrackInput>,
    pub(in crate::am_agent::win) up_next: Vec<AgentTrackInput>,
}

pub(in crate::am_agent::win) struct AgentSession {
    pub(in crate::am_agent::win) lib: *mut IAMPLibrary,
    pub(in crate::am_agent::win) my_pid: u32,
    pub(in crate::am_agent::win) agent_pid: Option<u32>,
    pub(in crate::am_agent::win) client_id: u32,
    pub(in crate::am_agent::win) pb_tok: EventRegistrationToken,
    pub(in crate::am_agent::win) pbcb_tok: EventRegistrationToken,
    pub(in crate::am_agent::win) next_cid: u64,
    pub(in crate::am_agent::win) next_fid: u64,
    pub(in crate::am_agent::win) next_seqid: u32,
    pub(in crate::am_agent::win) library_dbid: Option<u64>,
    pub(in crate::am_agent::win) cloud_lib_id_cache: HashMap<String, String>,
    pub(in crate::am_agent::win) grace_until: Instant,
    pub(in crate::am_agent::win) last_queue: Vec<AgentTrackInput>,
    pub(in crate::am_agent::win) original_queue: Vec<AgentTrackInput>,
    pub(in crate::am_agent::win) shuffle_active: bool,
    pub(in crate::am_agent::win) last_queue_pos: usize,
    pub(in crate::am_agent::win) last_up_next_len: usize,
    pub(in crate::am_agent::win) started_via_library_params: bool,
    pub(in crate::am_agent::win) loaded_queue_prefix_offset: usize,
    pub(in crate::am_agent::win) loaded_queue_initial_end_offset: usize,
    pub(in crate::am_agent::win) pending_queue_later: Option<PendingQueueLater>,
    pub(in crate::am_agent::win) pending_upcoming_queue_replace: Option<PendingUpcomingQueueReplace>,
    pub(in crate::am_agent::win) pending_user_queue_next: Option<PendingUserQueueNext>,
    pub(in crate::am_agent::win) in_flight_store_queue_wait: Option<(Instant, usize)>,
    pub(in crate::am_agent::win) applied_repeat_mode: Option<RepeatMode>,
    pub(in crate::am_agent::win) cmds: crate::amp_compat::PlaybackCommandTable,
    pub(in crate::am_agent::win) compat_report: crate::amp_compat::AmpCompatReport,
}

impl AgentSession {
    pub(in crate::am_agent::win) unsafe fn connect() -> Result<Self, String> {
        let _ = ensure_amp_proxy_dll()?;
        let _connect_com = init_com_and_security();

        // Ensure AppleMusic.exe UI frontend is NOT occupying the single Music MediaApp slot.
        close_apple_music_frontend_if_running();

        let mut raw_lib: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_AMP_MUSIC_LIBRARY,
            null_mut(),
            0x4, // CLSCTX_LOCAL_SERVER
            &IID_IAMP_LIBRARY,
            &mut raw_lib,
        );
        if hr < 0 || raw_lib.is_null() {
            if (hr as u32) == 0x80070005 {
                return Err(
                    "连接 Apple Music 播放服务被系统权限拦截 (0x80070005：当前 exe 处于 Windows 低完整性级别 Low Mandatory Level)。请打开正常权限目录下的 AM-Light.exe，或在终端执行 icacls \"程序目录\" /setintegritylevel Medium /T".to_string(),
                );
            }
            return Err(format!(
                "连接 Apple Music 播放服务 (AMPLibraryAgent) 失败 (HRESULT=0x{:08X})。请确认系统已安装 Apple Music。",
                hr as u32
            ));
        }
        let lib = raw_lib as *mut IAMPLibrary;
        set_active_lib_ptr(lib);
        crate::am_exclusive::notify_agent_launched();

        struct ConnectLibGuard {
            lib: *mut IAMPLibrary,
            pb_tok: EventRegistrationToken,
            pbcb_tok: EventRegistrationToken,
        }

        impl ConnectLibGuard {
            fn disarm(&mut self) {
                self.lib = null_mut();
                self.pb_tok.value = 0;
                self.pbcb_tok.value = 0;
            }
        }

        impl Drop for ConnectLibGuard {
            fn drop(&mut self) {
                if self.lib.is_null() {
                    return;
                }
                unsafe {
                    if self.pbcb_tok.value != 0 {
                        let _ = ((*(*self.lib).lp_vtbl)
                            .remove_playback_event_with_callback_handler)(
                            self.lib,
                            self.pbcb_tok,
                        );
                    }
                    if self.pb_tok.value != 0 {
                        let _ = ((*(*self.lib).lp_vtbl).remove_playback_event_handler)(
                            self.lib,
                            self.pb_tok,
                        );
                    }
                    clear_active_lib_ptr_if_matches(self.lib);
                    let _ = ((*(*self.lib).lp_vtbl).release)(self.lib);
                }
                self.lib = null_mut();
            }
        }

        let mut connect_guard = ConnectLibGuard {
            lib,
            pb_tok: EventRegistrationToken::default(),
            pbcb_tok: EventRegistrationToken::default(),
        };

        let my_pid = GetCurrentProcessId();
        let mut agent_pid: u32 = 0;
        let mut setup_res: i32 = 0;
        let hr_setup = ((*(*lib).lp_vtbl).setup)(lib, my_pid, &mut agent_pid, &mut setup_res);
        if hr_setup < 0 {
            if (hr_setup as u32) == 0x80070005 {
                return Err(
                    "AMPLibrary.Setup 被系统权限拦截 (0x80070005：当前 exe 处于 Windows 低完整性级别)。请打开正常权限目录下的 AM-Light.exe，或执行 icacls \"程序目录\" /setintegritylevel Medium /T".to_string(),
                );
            }
            return Err(format!("AMPLibrary.Setup 失败: 0x{:08X}", hr_setup as u32));
        }

        let mut pb_tok = EventRegistrationToken::default();
        let mut pbcb_tok = EventRegistrationToken::default();
        let hr_pb = ((*(*lib).lp_vtbl).add_playback_event_handler)(
            lib,
            (&raw mut PB_DELEGATE) as *mut c_void,
            &mut pb_tok,
        );
        connect_guard.pb_tok = pb_tok;
        let hr_pbcb = ((*(*lib).lp_vtbl).add_playback_event_with_callback_handler)(
            lib,
            (&raw mut PBCB_DELEGATE) as *mut c_void,
            &mut pbcb_tok,
        );
        connect_guard.pbcb_tok = pbcb_tok;
        LAST_PB_REG_HRS.store(((hr_pb as u32 as u64) << 32) | (hr_pbcb as u32 as u64), Ordering::Release);
        LAST_PB_REG_TOKS.store(((pb_tok.value as u64) << 32) | (pbcb_tok.value as u32 as u64), Ordering::Release);

        let mut h_start_res: HSTRING = null_mut();
        let hr_start = ((*(*lib).lp_vtbl).media_app_starting)(lib, 1 /* Music */, &mut h_start_res);
        if !h_start_res.is_null() {
            let _ = WindowsDeleteString(h_start_res);
        }
        if hr_start < 0 {
            return Err(format!(
                "AMPLibrary.MediaAppStarting 失败: 0x{:08X}",
                hr_start as u32
            ));
        }

        let mut open_op: *mut c_void = null_mut();
        let hr_open = ((*(*lib).lp_vtbl).media_app_open_library_async)(lib, &mut open_op);
        if hr_open < 0 {
            return Err(format!(
                "AMPLibrary.MediaAppOpenLibraryAsync 失败: 0x{:08X}",
                hr_open as u32
            ));
        }
        let open_hex = await_async_hstring(open_op, 20_000)?;
        let open_dbid = decode_bplist_hex(&open_hex)
            .ok()
            .and_then(|p| extract_library_dbid_from_plist(&p));

        // Query library location URL & persistent database ID (`library_dbid`)
        let mut lib_loc_url: Option<String> = None;
        let mut info_dbid: Option<u64> = None;
        let mut info_op: *mut c_void = null_mut();
        if ((*(*lib).lp_vtbl).media_app_get_library_info_async)(lib, &mut info_op) >= 0
            && !info_op.is_null()
        {
            if let Ok(info_hex) = await_async_hstring(info_op, 5_000) {
                if let Ok(info_plist) = decode_bplist_hex(&info_hex) {
                    lib_loc_url = info_plist
                        .get("responseDict")
                        .and_then(|d| d.get("library-location-url"))
                        .and_then(PlistValue::as_str)
                        .map(|s| s.to_string());
                    info_dbid = extract_library_dbid_from_plist(&info_plist);
                }
            }
        }
        let library_dbid = info_dbid.or(open_dbid);
        if let Some(dbid) = library_dbid {
            crate::logger::info(
                "AMAgent",
                &format!("已获取本机 Apple Music 资料库 DBID=0x{dbid:016x}"),
            );
        } else {
            crate::logger::warn(
                "AMAgent",
                "未能从 MediaAppGetLibraryInfoAsync / OpenLibraryAsync 提取 library persistent-id",
            );
        }

        let mut client_id: u32 = 0;
        let _ = ((*(*lib).lp_vtbl).get_client_id)(lib, &mut client_id);
        if client_id == 0 {
            if let Ok(h_name) = rust_to_hstring("Music") {
                let mut reg_res = RegisterClientResult::default();
                let _ = ((*(*lib).lp_vtbl).register_library_client)(lib, h_name, 200, &mut reg_res);
                let _ = WindowsDeleteString(h_name);
                if reg_res.client_id != 0 {
                    client_id = reg_res.client_id;
                }
            }
            let _ = ((*(*lib).lp_vtbl).get_client_id)(lib, &mut client_id);
            if client_id == 0 {
                client_id = 200;
            }
        }

        if let Ok(h_empty) = rust_to_hstring(&empty_dict_hex()) {
            let mut dom_op: *mut c_void = null_mut();
            if ((*(*lib).lp_vtbl).open_domains_async)(lib, 1, client_id, h_empty, &mut dom_op) >= 0
                && !dom_op.is_null()
            {
                let _ = await_async_hstring(dom_op, 12_000);
            }
            let _ = WindowsDeleteString(h_empty);
        }

        let mut state_code: i32 = 0;
        let _ = ((*(*lib).lp_vtbl).get_state)(lib, &mut state_code);

        let resolved_agent_pid = if agent_pid > 0 {
            Some(agent_pid)
        } else {
            list_matching_pids("AMPLibraryAgent.exe").into_iter().next()
        };
        let (mut compat_report, full_cmds) =
            crate::amp_compat::resolve_compat_report_for_pid(resolved_agent_pid);

        let initial_vol = SHARED.read().map(|s| s.volume).unwrap_or(0.75);
        LAST_KNOWN_CONNECTED.store(true, Ordering::Release);
        if let Ok(mut snap) = SHARED.write() {
            snap.connected = true;
            snap.agent_pid = resolved_agent_pid;
            snap.client_id = client_id;
            snap.state_code = state_code;
            snap.compat_report = Some(compat_report.clone());
            if let Some(loc) = lib_loc_url {
                snap.prefs.library_location_url = Some(loc);
            }
        }

        connect_guard.disarm();
        let mut sess = Self {
            lib,
            my_pid,
            agent_pid: resolved_agent_pid,
            client_id,
            pb_tok,
            pbcb_tok,
            next_cid: 100,
            next_fid: 1,
            next_seqid: 1,
            library_dbid,
            cloud_lib_id_cache: HashMap::new(),
            grace_until: Instant::now(),
            last_queue: Vec::new(),
            original_queue: Vec::new(),
            shuffle_active: false,
            last_queue_pos: 0,
            last_up_next_len: 0,
            started_via_library_params: false,
            loaded_queue_prefix_offset: 0,
            loaded_queue_initial_end_offset: 0,
            pending_queue_later: None,
            pending_upcoming_queue_replace: None,
            pending_user_queue_next: None,
            in_flight_store_queue_wait: None,
            applied_repeat_mode: None,
            cmds: compat_report.cmd_table,
            compat_report: compat_report.clone(),
        };

        // Layer 3: Read-only live IPC probe verification (`GetPrefs` & `GetPlayQueueState`)
        sess.run_live_compat_probes(&mut compat_report);
        sess.cmds = compat_report.cmd_table;
        sess.compat_report = compat_report.clone();
        if let Ok(mut snap) = SHARED.write() {
            snap.compat_report = Some(compat_report.clone());
        }

        let summary_line = format!(
            "Connected AMPLibraryAgent pid={:?} | {} | outdated={} | profile={} source={} live_verified={} probe=[{}] | {}",
            resolved_agent_pid,
            compat_report.version_display(),
            compat_report.is_outdated,
            compat_report.profile_id.as_str(),
            compat_report.resolution_source.as_str(),
            compat_report.live_verified,
            compat_report.live_probe_note.as_deref().unwrap_or("-"),
            compat_report.core_cmd_summary(),
        );
        if compat_report.live_verified
            && compat_report.profile_diff_notes.is_empty()
            && !compat_report.is_outdated
        {
            crate::logger::info("amp_compat", &summary_line);
        } else {
            crate::logger::warn("amp_compat", &summary_line);
            if !compat_report.live_verified || !compat_report.profile_diff_notes.is_empty() {
                crate::amp_compat::dump_command_table_to_log(
                    &compat_report,
                    full_cmds.as_ref(),
                );
            }
        }

        // Apply initial volume and sync live audio quality prefs from AMPLibraryAgent
        let _ = sess.exec_playback_cmd(
            sess.cmds.set_volume,
            Some(PlistValue::dict([("volume", PlistValue::Real(initial_vol))])),
        );
        let _ = sess.sync_prefs_from_agent();

        Ok(sess)
    }

    pub(in crate::am_agent::win) unsafe fn probe_get_prefs_cmd(&mut self, cmd_id: u32) -> bool {
        let params = PlistValue::dict([(
            "[prefNames]",
            PlistValue::Array(vec![PlistValue::String("losslessEnabled".to_string())]),
        )]);
        match self.exec_playback_cmd(cmd_id, Some(params)) {
            Ok(resp) => {
                let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                err == 0
                    && resp
                        .get("responseDict")
                        .and_then(|d| d.get("prefsDict"))
                        .is_some()
            }
            Err(_) => false,
        }
    }

    pub(in crate::am_agent::win) unsafe fn probe_get_play_queue_state_cmd(&mut self, cmd_id: u32) -> (bool, bool) {
        match self.exec_playback_cmd(cmd_id, None) {
            Ok(resp) => {
                let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                let has_sections = resp
                    .get("responseDict")
                    .and_then(|d| d.get("Sections"))
                    .is_some();
                (err == 0, has_sections)
            }
            Err(_) => (false, false),
        }
    }

    pub(in crate::am_agent::win) unsafe fn run_live_compat_probes(
        &mut self,
        report: &mut crate::amp_compat::AmpCompatReport,
    ) {
        let mut probe_notes = Vec::new();
        let mut used_fallback = false;

        // 1. Read-only GetPrefs probe (expect err==0 & responseDict.prefsDict)
        let primary_prefs = report.cmd_table.get_prefs;
        let mut prefs_ok = self.probe_get_prefs_cmd(primary_prefs);
        if !prefs_ok {
            for &cand in &[5037u32, 5036u32, 5031u32] {
                if cand == primary_prefs {
                    continue;
                }
                if self.probe_get_prefs_cmd(cand) {
                    prefs_ok = true;
                    used_fallback = true;
                    report.cmd_table.get_prefs = cand;
                    report.cmd_table.set_prefs = cand + 1;
                    match cand {
                        5037 => {
                            report.cmd_table.get_lyrics = 5029;
                            report.cmd_table.set_volume = 5015;
                        }
                        5036 => {
                            report.cmd_table.get_lyrics = 5028;
                            report.cmd_table.set_volume = 5013;
                        }
                        5031 => {
                            report.cmd_table.get_lyrics = 5023;
                            report.cmd_table.set_volume = 5013;
                        }
                        _ => {}
                    }
                    report.profile_diff_notes.push(format!(
                        "LiveProbeFallback: GetPrefs {primary_prefs} -> {cand}, SetPrefs -> {}",
                        cand + 1
                    ));
                    break;
                }
            }
        }
        probe_notes.push(format!(
            "GetPrefs({})={}",
            report.cmd_table.get_prefs,
            if prefs_ok { "OK" } else { "FAIL" }
        ));

        // 2. Read-only GetPlayQueueState probe (expect err==0, preferring responseDict.Sections)
        let primary_queue = report.cmd_table.get_play_queue_state;
        let (primary_q_ok, primary_q_sections) =
            self.probe_get_play_queue_state_cmd(primary_queue);
        let mut queue_ok = primary_q_ok;
        if !primary_q_ok || !primary_q_sections {
            for &cand in &[5031u32, 5030u32, 5025u32] {
                if cand == primary_queue {
                    continue;
                }
                let (cand_ok, cand_sections) = self.probe_get_play_queue_state_cmd(cand);
                let prefer_cand = (!primary_q_ok && cand_ok)
                    || (!primary_q_sections && cand_ok && cand_sections);
                if prefer_cand {
                    queue_ok = true;
                    used_fallback = true;
                    report.cmd_table.get_play_queue_state = cand;
                    report.cmd_table.play_play_queue_item = cand + 2;
                    report.cmd_table.delete_play_queue_items = cand + 4;
                    report.cmd_table.clear_play_queue_section = cand + 5;
                    report.profile_diff_notes.push(format!(
                        "LiveProbeFallback: GetPlayQueueState {primary_queue} -> {cand}"
                    ));
                    break;
                }
            }
        }
        probe_notes.push(format!(
            "GetPlayQueueState({})={}",
            report.cmd_table.get_play_queue_state,
            if queue_ok { "OK" } else { "FAIL" }
        ));

        if used_fallback {
            report.resolution_source =
                crate::amp_compat::CommandResolutionSource::LiveProbeFallback;
            report.profile_id = report.cmd_table.matching_known_profile();
        }
        report.live_verified = prefs_ok && queue_ok;
        report.live_probe_note = Some(probe_notes.join(" · "));
    }

    pub(in crate::am_agent::win) unsafe fn exec_subsystem_cmd(
        &mut self,
        subsystem_id: i64,
        command_id: u32,
        params: Option<PlistValue>,
    ) -> Result<PlistValue, String> {
        self.next_cid += 1;
        let mut envelope = BTreeMap::new();
        envelope.insert("cid".to_string(), PlistValue::UInt(self.next_cid));
        envelope.insert("subsystem-id".to_string(), PlistValue::Int(subsystem_id));
        envelope.insert("command-id".to_string(), PlistValue::Int(command_id as i64));
        if let Some(p) = params {
            envelope.insert("command-params".to_string(), p);
        }

        let hex_cmd = encode_bplist_hex(&PlistValue::Dict(envelope));
        let h_cmd = rust_to_hstring(&hex_cmd)?;
        let mut op: *mut c_void = null_mut();
        let hr = ((*(*self.lib).lp_vtbl).media_app_exec_agent_command_async)(
            self.lib,
            h_cmd,
            &mut op,
        );
        let _ = WindowsDeleteString(h_cmd);
        if hr < 0 {
            return Err(format!(
                "执行播放服务指令 ({subsystem_id}:{command_id}) 失败: HRESULT=0x{:08X}",
                hr as u32
            ));
        }
        let out_hex = await_async_hstring(op, 15_000)?;
        decode_bplist_hex(&out_hex)
    }

    pub(in crate::am_agent::win) unsafe fn exec_playback_cmd(
        &mut self,
        command_id: u32,
        params: Option<PlistValue>,
    ) -> Result<PlistValue, String> {
        self.exec_subsystem_cmd(2, command_id, params)
    }

    /// Queries `AMPLibraryAgent` via `MediaAppExecFetchRequestAsync` (`DBFetchKind::eFindLibraryItems = 0x6d`)
    /// to resolve an uploaded/cloud `cloudUniversalLibraryID` (`i.*`) into its local canonical `libraryItemID`
    /// (`DBID:0x...-PID:0x...-PPID:0x...-PIPID:0x...-IKIND:eSong|eMusicVideo`).
    /// Always releases and closes the server-side fetch request via RAII guards, even on early error returns.
    pub(in crate::am_agent::win) unsafe fn resolve_cloud_library_item_id(
        &mut self,
        cloud_id: &str,
        kind: Option<&str>,
    ) -> Result<String, LibraryResolveError> {
        self.resolve_cloud_library_item_id_with_timeout(cloud_id, kind, 12_000)
    }

    pub(in crate::am_agent::win) unsafe fn resolve_cloud_library_item_id_with_timeout(
        &mut self,
        cloud_id: &str,
        kind: Option<&str>,
        timeout_ms: u64,
    ) -> Result<String, LibraryResolveError> {
        let cid = cloud_id.trim();
        if cid.is_empty() {
            return Err(LibraryResolveError::NotSynced(
                CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
            ));
        }
        if cid.starts_with("DBID:0x") && cid.contains("-PID:0x") {
            return Ok(cid.to_string());
        }
        if let Some(cached) = self.cloud_lib_id_cache.get(cid) {
            return Ok(cached.clone());
        }
        let Some(dbid) = self.library_dbid.filter(|&d| d != 0) else {
            crate::logger::warn(
                "AMAgent",
                &format!("resolve_cloud_library_item_id({cid}): 缺少 library_dbid"),
            );
            return Err(LibraryResolveError::NotSynced(
                CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
            ));
        };

        let fid = self.next_fid.max(1);
        self.next_fid = fid.wrapping_add(1).max(1);
        let seqid = self.next_seqid.max(1);
        self.next_seqid = seqid.wrapping_add(1).max(1);

        let req = build_find_library_items_request_plist(dbid, fid, seqid, cid, kind);
        let hex_req = encode_bplist_hex(&req);
        let h_req = rust_to_hstring(&hex_req).map_err(LibraryResolveError::Transport)?;
        let mut op: *mut c_void = null_mut();
        let hr = ((*(*self.lib).lp_vtbl).media_app_exec_fetch_request_async)(
            self.lib,
            h_req,
            &mut op,
        );
        let _ = WindowsDeleteString(h_req);
        if hr < 0 || op.is_null() {
            return Err(LibraryResolveError::Transport(format!(
                "执行资料库曲目查询 (eFindLibraryItems) 失败: HRESULT=0x{:08X}",
                hr as u32
            )));
        }

        // Construct RAII cleanup guard IMMEDIATELY after `media_app_exec_fetch_request_async`
        // succeeds so server-side fetch state is always released/closed even if awaiting or
        // decoding the response fails.
        let mut fetch_cleanup = FetchRequestCleanupGuard {
            lib: self.lib,
            dbid,
            fid,
        };

        let out_hex = await_async_hstring(op, timeout_ms.max(250))
            .map_err(LibraryResolveError::Transport)?;
        let resp = decode_bplist_hex(&out_hex).map_err(LibraryResolveError::Transport)?;
        if let Some(echoed_fid) = resp
            .get("fid")
            .and_then(PlistValue::as_u64)
            .filter(|&f| f != 0)
        {
            fetch_cleanup.fid = echoed_fid;
        }

        let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if err_code != 0 {
            crate::logger::warn(
                "AMAgent",
                &format!("eFindLibraryItems({cid}) 返回 err={err_code}"),
            );
            return Err(LibraryResolveError::NotSynced(
                CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
            ));
        }

        let resp_dict = resp.get("responseDict").ok_or_else(|| {
            crate::logger::warn(
                "AMAgent",
                &format!("eFindLibraryItems({cid}) 响应缺少 responseDict"),
            );
            LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
        })?;
        let resp_dbid = resp_dict
            .get("dbID")
            .and_then(plist_u64_bits)
            .filter(|&d| d != 0)
            .unwrap_or(dbid);
        let sections = resp_dict
            .get("sectionArray")
            .and_then(PlistValue::as_array)
            .ok_or_else(|| {
                crate::logger::warn(
                    "AMAgent",
                    &format!("eFindLibraryItems({cid}) 响应缺少 sectionArray"),
                );
                LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
            })?;

        let mut resolved_lib_id: Option<String> = None;
        for sec in sections {
            // Apple's AMPLibraryAgent literally spells this key `"sectioKind"` (missing `'n'`).
            // Check both spellings defensively in case a future Apple Music build fixes the typo.
            let sec_kind = sec
                .get("sectioKind")
                .or_else(|| sec.get("sectionKind"))
                .and_then(PlistValue::as_i64)
                .unwrap_or(0);
            if sec_kind != 1 {
                continue;
            }
            let item_count = sec
                .get("itemCount")
                .and_then(PlistValue::as_u64)
                .unwrap_or(0) as usize;
            if item_count == 0 {
                break;
            }
            // Small fetch responses (`useSMB == false`) embed results inline in `resultsArray`;
            // larger responses (`useSMB == true`) stream 40-byte `DBItemIdentifier` records via Win32 shared memory.
            if let Some(results_arr) = sec.get("resultsArray").and_then(PlistValue::as_array) {
                let records = parse_fetch_results_array_identifiers(results_arr, resp_dbid);
                resolved_lib_id = records.into_iter().find_map(|r| r.to_library_item_id());
                break;
            }
            let Some(buf_name) = sec
                .get("bufferName")
                .and_then(PlistValue::as_str)
                .filter(|s| !s.is_empty())
            else {
                break;
            };
            let buf_size = sec
                .get("bufferSize")
                .and_then(PlistValue::as_u64)
                .unwrap_or(0) as usize;
            if let Err(bounds_err) =
                validate_db_item_identifiers_shm_bounds(item_count, buf_size)
            {
                crate::logger::warn(
                    "AMAgent",
                    &format!("eFindLibraryItems({cid}) 共享内存边界校验失败: {bounds_err}"),
                );
                break;
            }
            let mapped = MappedSharedMemoryGuard::open_read(buf_name, buf_size).map_err(
                |e| {
                    crate::logger::warn(
                        "AMAgent",
                        &format!("eFindLibraryItems({cid}) 映射共享内存失败: {e}"),
                    );
                    LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
                },
            )?;
            let records = parse_db_item_identifiers_buffer(mapped.as_bytes(), item_count);
            drop(mapped);
            resolved_lib_id = records.into_iter().find_map(|r| r.to_library_item_id());
            break;
        }

        if let Some(lib_id) = resolved_lib_id {
            self.cloud_lib_id_cache.insert(cid.to_string(), lib_id.clone());
            Ok(lib_id)
        } else {
            crate::logger::warn(
                "AMAgent",
                &format!("eFindLibraryItems({cid}) 未在本机资料库缓存中找到匹配曲目"),
            );
            Err(LibraryResolveError::NotSynced(
                CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
            ))
        }
    }

    /// Resolves a list of `(cloud_id, kind)` pairs deterministically 1-by-1 (backed by
    /// `self.cloud_lib_id_cache`) within a bounded 20s wall-clock budget so a huge library
    /// query can never head-of-line block queued `control()` commands indefinitely.
    pub(in crate::am_agent::win) unsafe fn resolve_cloud_library_item_ids(
        &mut self,
        items: &[(&str, Option<&str>)],
    ) -> HashMap<String, String> {
        const CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET: Duration = Duration::from_secs(20);
        let deadline = Instant::now() + CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET;
        let mut out = HashMap::new();
        for (idx, &(cloud_id, kind)) in items.iter().enumerate() {
            let cid = cloud_id.trim();
            if cid.is_empty() || out.contains_key(cid) {
                continue;
            }
            if let Some(cached) = self.cloud_lib_id_cache.get(cid) {
                out.insert(cid.to_string(), cached.clone());
                continue;
            }
            let remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining_ms < 250 {
                crate::logger::warn(
                    "AMAgent",
                    &format!(
                        "批量解析上传曲目达到 {}s 总耗时预算，已解析 {} 首，剩余 {} 首延后以避免阻塞控制指令",
                        CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET.as_secs(),
                        out.len(),
                        items.len().saturating_sub(idx),
                    ),
                );
                break;
            }
            let per_item_timeout = remaining_ms.min(12_000);
            match self.resolve_cloud_library_item_id_with_timeout(cid, kind, per_item_timeout) {
                Ok(lib_id) => {
                    out.insert(cid.to_string(), lib_id);
                }
                Err(e) => {
                    crate::logger::warn(
                        "AMAgent",
                        &format!("批量解析上传曲目失败 cloud_id={cid}: {}", e.as_str()),
                    );
                }
            }
        }
        out
    }

    pub(in crate::am_agent::win) fn cancel_pending_queue_later(&mut self) {
        self.pending_queue_later = None;
        self.pending_upcoming_queue_replace = None;
    }

    pub(in crate::am_agent::win) fn cancel_pending_user_queue_next(&mut self) {
        self.pending_user_queue_next = None;
        self.in_flight_store_queue_wait = None;
    }

    pub(in crate::am_agent::win) fn cancel_pending_user_queue_next_with_rollback(&mut self) -> usize {
        self.in_flight_store_queue_wait = None;
        let Some(pending) = self.pending_user_queue_next.take() else {
            return 0;
        };
        let expected_epoch = pending.cmd_epoch;
        let undispatched = pending.into_undispatched_tracks();
        self.rollback_undispatched_user_queue_next(&undispatched, expected_epoch)
    }

    pub(in crate::am_agent::win) fn has_pending_queue_later(&self) -> bool {
        self.pending_queue_later
            .as_ref()
            .is_some_and(|p| !p.runs.is_empty())
    }

    pub(in crate::am_agent::win) fn has_pending_upcoming_queue_replace(&self) -> bool {
        self.pending_upcoming_queue_replace.is_some()
    }

    pub(in crate::am_agent::win) fn has_pending_user_queue_next(&self) -> bool {
        self.pending_user_queue_next
            .as_ref()
            .is_some_and(|p| !p.entries.is_empty())
    }

    pub(in crate::am_agent::win) fn has_any_pending_queue_work(&self) -> bool {
        self.has_pending_queue_later()
            || self.has_pending_upcoming_queue_replace()
            || self.has_pending_user_queue_next()
    }

    pub(in crate::am_agent::win) unsafe fn check_in_flight_store_queue_wait(
        &mut self,
        now: Instant,
    ) -> Option<(Instant, usize)> {
        let (sent_at, prev_up_next_len) = self.in_flight_store_queue_wait?;
        if self.last_up_next_len > prev_up_next_len
            || now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT
        {
            self.in_flight_store_queue_wait = None;
            return None;
        }
        let _ = self.sync_queue_state();
        if self.last_up_next_len > prev_up_next_len
            || Instant::now().saturating_duration_since(sent_at)
                >= PENDING_QUEUE_LATER_STORE_STEP_WAIT
        {
            self.in_flight_store_queue_wait = None;
            None
        } else {
            Some((sent_at, prev_up_next_len))
        }
    }

    pub(in crate::am_agent::win) fn insert_track_into_last_queue(
        &mut self,
        track: AgentTrackInput,
        snap_adam_id: Option<&str>,
        snap_cloud_id: Option<&str>,
        snap_req_id: Option<&str>,
        snap_lib_id: Option<&str>,
        snap_title: &str,
        snap_artist: &str,
        current_fallback: Option<AgentTrackInput>,
        live_seed: Option<Vec<AgentTrackInput>>,
    ) {
        if self.last_queue.is_empty() {
            if let Some(seed) = live_seed {
                self.last_queue = seed;
                self.last_queue_pos = 0;
            }
        }
        let cur_pos = find_track_pos_in_queue_with_meta_fallback(
            &self.last_queue,
            snap_adam_id,
            snap_cloud_id,
            snap_req_id,
            snap_lib_id,
            snap_title,
            snap_artist,
            &self.cloud_lib_id_cache,
        )
        .or_else(|| {
            (!self.last_queue.is_empty() && self.last_queue_pos < self.last_queue.len())
                .then_some(self.last_queue_pos)
        });
        let insert_idx = insert_track_after_current_in_queue(
            &mut self.last_queue,
            track.clone(),
            cur_pos,
            current_fallback.clone(),
        );
        if !self.original_queue.is_empty() {
            let orig_cur_pos = find_track_pos_in_queue_with_meta_fallback(
                &self.original_queue,
                snap_adam_id,
                snap_cloud_id,
                snap_req_id,
                snap_lib_id,
                snap_title,
                snap_artist,
                &self.cloud_lib_id_cache,
            );
            let _ = insert_track_after_current_in_queue(
                &mut self.original_queue,
                track,
                orig_cur_pos,
                current_fallback,
            );
        }
        if insert_idx <= self.loaded_queue_prefix_offset {
            self.loaded_queue_prefix_offset = self.loaded_queue_prefix_offset.saturating_add(1);
        }
        if insert_idx <= self.loaded_queue_initial_end_offset.saturating_add(1) {
            self.loaded_queue_initial_end_offset = self
                .loaded_queue_initial_end_offset
                .saturating_add(1)
                .min(self.last_queue.len().saturating_sub(1));
        }
    }

    pub(in crate::am_agent::win) fn rollback_tracks_from_last_queue(
        &mut self,
        undispatched: &[AgentTrackInput],
        snap_adam_id: Option<&str>,
        snap_cloud_id: Option<&str>,
        snap_req_id: Option<&str>,
        snap_lib_id: Option<&str>,
        snap_title: &str,
        snap_artist: &str,
    ) -> usize {
        if self.last_queue.is_empty() || undispatched.is_empty() {
            return 0;
        }
        let cur_pos = find_track_pos_in_queue_with_meta_fallback(
            &self.last_queue,
            snap_adam_id,
            snap_cloud_id,
            snap_req_id,
            snap_lib_id,
            snap_title,
            snap_artist,
            &self.cloud_lib_id_cache,
        )
        .or_else(|| {
            (!self.last_queue.is_empty() && self.last_queue_pos < self.last_queue.len())
                .then_some(self.last_queue_pos)
        });
        let mut last_pos = self.last_queue_pos;
        let mut prefix_off = self.loaded_queue_prefix_offset;
        let mut end_off = self.loaded_queue_initial_end_offset;
        let removed = rollback_undispatched_queue_next_entries_with_indices(
            &mut self.last_queue,
            cur_pos,
            undispatched,
            |removed_idx| {
                if removed_idx < last_pos {
                    last_pos = last_pos.saturating_sub(1);
                }
                if removed_idx < prefix_off {
                    prefix_off = prefix_off.saturating_sub(1);
                }
                if removed_idx <= end_off {
                    end_off = end_off.saturating_sub(1);
                }
            },
        );
        if removed > 0 {
            let max_idx = self.last_queue.len().saturating_sub(1);
            self.last_queue_pos = last_pos.min(max_idx);
            self.loaded_queue_prefix_offset = prefix_off.min(max_idx);
            self.loaded_queue_initial_end_offset = end_off.min(max_idx);
        }
        if !self.original_queue.is_empty() {
            let orig_cur_pos = find_track_pos_in_queue_with_meta_fallback(
                &self.original_queue,
                snap_adam_id,
                snap_cloud_id,
                snap_req_id,
                snap_lib_id,
                snap_title,
                snap_artist,
                &self.cloud_lib_id_cache,
            );
            let _ = rollback_undispatched_queue_next_entries(
                &mut self.original_queue,
                orig_cur_pos,
                undispatched,
            );
        }
        removed
    }

    pub(in crate::am_agent::win) fn rollback_undispatched_user_queue_next(
        &mut self,
        undispatched: &[AgentTrackInput],
        expected_cmd_epoch: u64,
    ) -> usize {
        if undispatched.is_empty() {
            return 0;
        }
        let snap_ctx = SHARED.write().ok().map(|mut snap| {
            if snap.cmd_epoch != expected_cmd_epoch {
                return (
                    false,
                    0usize,
                    None,
                    None,
                    None,
                    None,
                    String::new(),
                    String::new(),
                );
            }
            let desc_ids =
                extract_track_identities_from_desc(snap.current_descriptor.as_ref());
            let s_aid = snap.adam_id.clone().or(desc_ids.primary_id);
            let s_cid = desc_ids.cloud_universal_id;
            let s_rid = snap.requested_track_id.clone();
            let s_lid = desc_ids
                .library_item_id
                .or_else(|| snap.requested_library_item_id.clone());
            let s_title = snap.title.clone();
            let s_artist = snap.artist.clone();
            let removed_shared = rollback_queue_next_from_shared_snapshot(
                &mut snap,
                expected_cmd_epoch,
                undispatched,
                &self.cloud_lib_id_cache,
            );
            (
                true,
                removed_shared,
                s_aid,
                s_cid,
                s_rid,
                s_lid,
                s_title,
                s_artist,
            )
        });
        let Some((same_epoch, removed_shared, s_aid, s_cid, s_rid, s_lid, s_title, s_artist)) =
            snap_ctx
        else {
            return 0;
        };
        if !same_epoch {
            return 0;
        }
        let removed_local = self.rollback_tracks_from_last_queue(
            undispatched,
            s_aid.as_deref(),
            s_cid.as_deref(),
            s_rid.as_deref(),
            s_lid.as_deref(),
            &s_title,
            &s_artist,
        );
        if removed_shared > 0 {
            bump_state_seq();
            crate::audio_viz::wake_registered_ui_window();
        }
        removed_shared.max(removed_local)
    }

    pub(in crate::am_agent::win) unsafe fn dispatch_user_queue_next(
        &mut self,
        track: &AgentTrackInput,
    ) -> Result<(&'static str, i64), String> {
        match build_queue_next_segment(track) {
            PlannedPlaybackSegment::Store { .. } => {
                let params = build_queue_next_plist(track, None)?;
                let resp =
                    self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))?;
                let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                if err_code != 0 {
                    crate::logger::warn(
                        "AMAgent",
                        &format!(
                            "queueNext (storeParams, id={}, title='{}') 返回 err={err_code}",
                            track.effective_adam_id(),
                            track.name
                        ),
                    );
                    return Err(format!(
                        "AMPLibraryAgent queueNext (storeParams) 返回错误码 err={err_code}"
                    ));
                }
                Ok(("storeParams", err_code))
            }
            PlannedPlaybackSegment::Library { .. } => {
                let cid = track.id.trim();
                let resolved_map =
                    self.resolve_cloud_library_item_ids(&[(cid, track.kind.as_deref())]);
                let Some(lib_id) = resolved_map.get(cid).cloned() else {
                    crate::logger::warn(
                        "AMAgent",
                        &format!(
                            "queueNext 解析上传曲目失败 id={} title='{}'",
                            track.id, track.name
                        ),
                    );
                    return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
                };
                cache_library_item_meta(track, &lib_id);
                let params = build_queue_next_plist(track, Some(&lib_id))?;
                let resp =
                    self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))?;
                let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                if err_code != 0 {
                    crate::logger::warn(
                        "AMAgent",
                        &format!(
                            "queueNext (libraryParams, id={}, lib_id={lib_id}, title='{}') 返回 err={err_code}",
                            track.id, track.name
                        ),
                    );
                    return Err(format!(
                        "AMPLibraryAgent queueNext (libraryParams) 返回错误码 err={err_code}"
                    ));
                }
                Ok(("libraryParams", err_code))
            }
        }
    }

    pub(in crate::am_agent::win) unsafe fn dispatch_queue_later_segment(
        &mut self,
        seg: &PlannedPlaybackSegment,
        queue_action: &str,
    ) -> Option<(&'static str, usize, i64)> {
        match seg {
            PlannedPlaybackSegment::Store { tracks, .. } => {
                if tracks.is_empty() {
                    return None;
                }
                let params = build_store_queue_params(tracks, queue_action);
                match self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params)) {
                    Ok(q_resp) => {
                        let q_err = q_resp
                            .get("err")
                            .and_then(PlistValue::as_i64)
                            .unwrap_or(0);
                        if q_err != 0 {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "{queue_action} (storeParams, len={}) 返回 err={q_err}",
                                    tracks.len()
                                ),
                            );
                        }
                        Some(("storeParams", tracks.len(), q_err))
                    }
                    Err(e) => {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "{queue_action} (storeParams, len={}) 失败: {e}",
                                tracks.len()
                            ),
                        );
                        None
                    }
                }
            }
            PlannedPlaybackSegment::Library { tracks } => {
                if tracks.is_empty() {
                    return None;
                }
                let lookup_items: Vec<(&str, Option<&str>)> = tracks
                    .iter()
                    .map(|t| (t.id.trim(), t.kind.as_deref()))
                    .collect();
                let resolved_map = self.resolve_cloud_library_item_ids(&lookup_items);
                let mut lib_descs = Vec::with_capacity(tracks.len());
                let mut queued_lib_ids = Vec::with_capacity(tracks.len());
                for t in tracks {
                    if let Some(lib_id) = resolved_map.get(t.id.trim()) {
                        cache_library_item_meta(t, lib_id);
                        queued_lib_ids.push(lib_id.clone());
                        lib_descs.push(build_library_item_descriptor(
                            lib_id,
                            t.kind.as_deref(),
                        ));
                    } else {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "跳过 {queue_action} 中未同步到本机的上传曲目 id={} title='{}'",
                                t.id, t.name
                            ),
                        );
                    }
                }
                if lib_descs.is_empty() {
                    return None;
                }
                let queued_len = lib_descs.len();
                let params = build_library_playback_params(lib_descs, queue_action);
                match self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params)) {
                    Ok(q_resp) => {
                        let q_err = q_resp
                            .get("err")
                            .and_then(PlistValue::as_i64)
                            .unwrap_or(0);
                        if q_err != 0 {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "{queue_action} (libraryParams, action={queue_action}, len={queued_len}, ids={:?}) 返回 err={q_err}",
                                    queued_lib_ids
                                ),
                            );
                        }
                        Some(("libraryParams", queued_len, q_err))
                    }
                    Err(e) => {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "{queue_action} (libraryParams, len={queued_len}) 失败: {e}"
                            ),
                        );
                        None
                    }
                }
            }
        }
    }

    /// Flushes deferred mixed-queue `queueLater`/`queueNext` segments strictly AFTER the primary `play`
    /// track for `cmd_epoch` has settled inside `AMPLibraryAgent` (preventing synchronous
    /// `libraryParams` queuing from cancelling or preempting `AMPLibraryAgent`'s single
    /// in-flight `mPreflightHandler` slot for async `storeParams` `play`).
    pub(in crate::am_agent::win) unsafe fn try_flush_pending_queue_later(&mut self) -> Vec<(&'static str, usize, i64)> {
        let mut dispatched = Vec::new();
        loop {
            let Some(ref pending) = self.pending_queue_later else {
                break;
            };
            let queue_action = pending.queue_action;
            let action = SHARED
                .read()
                .ok()
                .map(|snap| {
                    pending.evaluate(&snap, Some(self.last_up_next_len), Instant::now())
                })
                .unwrap_or(PendingQueueLaterAction::Discard);
            match action {
                PendingQueueLaterAction::Discard => {
                    self.pending_queue_later = None;
                    break;
                }
                PendingQueueLaterAction::Wait => {
                    break;
                }
                PendingQueueLaterAction::DispatchNext => {
                    let Some(seg) = self
                        .pending_queue_later
                        .as_mut()
                        .and_then(|p| p.runs.pop_front())
                    else {
                        self.pending_queue_later = None;
                        break;
                    };
                    if let Some(p) = self.pending_queue_later.as_mut() {
                        p.awaiting_store_run_since = None;
                    }
                    let is_store = matches!(seg, PlannedPlaybackSegment::Store { .. });
                    let has_more = self
                        .pending_queue_later
                        .as_ref()
                        .is_some_and(|p| !p.runs.is_empty());
                    let has_user_next = self.has_pending_user_queue_next();
                    if is_store && (has_more || has_user_next) {
                        // Refresh authoritative `self.last_up_next_len` BEFORE sending an async
                        // `storeParams` run followed by more segments or user `queueNext` items,
                        // so neither a preceding synchronous `libraryParams` run nor a stale
                        // count can prematurely fire or stall `awaiting_store_run_since`.
                        let _ = self.sync_queue_state();
                    }
                    let pre_store_up_next_len = self.last_up_next_len;
                    let dispatch_res = self.dispatch_queue_later_segment(&seg, queue_action);
                    let store_dispatched_ok =
                        dispatch_res.is_some_and(|(_, _, err)| err == 0);
                    if let Some(res) = dispatch_res {
                        if res.0 == "libraryParams" && res.2 == 0 {
                            self.last_up_next_len =
                                self.last_up_next_len.saturating_add(res.1);
                        }
                        dispatched.push(res);
                    }
                    if !has_more {
                        self.pending_queue_later = None;
                        if is_store && store_dispatched_ok {
                            let wait_mark = Some((Instant::now(), pre_store_up_next_len));
                            self.in_flight_store_queue_wait = wait_mark;
                            if let Some(u) = self.pending_user_queue_next.as_mut() {
                                u.awaiting_store_run_since = wait_mark;
                            }
                        }
                        break;
                    }
                    if is_store && store_dispatched_ok {
                        if let Some(p) = self.pending_queue_later.as_mut() {
                            p.awaiting_store_run_since =
                                Some((Instant::now(), pre_store_up_next_len));
                        }
                        break;
                    }
                }
            }
        }
        dispatched
    }

    /// Flushes user-initiated `"queueNext"` tracks strictly AFTER primary play settles AND
    /// `self.pending_queue_later` has finished draining. Dispatches oldest-first (`pop_front`)
    /// so Apple Music's prepend-at-`upNext[0]` behavior leaves the newest click at `upNext[0]`.
    pub(in crate::am_agent::win) unsafe fn try_flush_pending_user_queue_next(&mut self) -> Vec<(&'static str, i64)> {
        let mut dispatched = Vec::new();
        loop {
            let has_pending_later =
                self.has_pending_queue_later() || self.has_pending_upcoming_queue_replace();
            let Some(ref pending) = self.pending_user_queue_next else {
                break;
            };
            let action = SHARED
                .read()
                .ok()
                .map(|snap| {
                    pending.evaluate(
                        &snap,
                        has_pending_later,
                        Some(self.last_up_next_len),
                        Instant::now(),
                    )
                })
                .unwrap_or(PendingUserQueueNextAction::Discard);
            match action {
                PendingUserQueueNextAction::Discard => {
                    if let Some(pending) = self.pending_user_queue_next.take() {
                        self.in_flight_store_queue_wait = None;
                        let expected_epoch = pending.cmd_epoch;
                        let undispatched = pending.into_undispatched_tracks();
                        self.rollback_undispatched_user_queue_next(
                            &undispatched,
                            expected_epoch,
                        );
                    }
                    break;
                }
                PendingUserQueueNextAction::Wait => {
                    break;
                }
                PendingUserQueueNextAction::DispatchNext => {
                    let Some(entry) = self
                        .pending_user_queue_next
                        .as_mut()
                        .and_then(|p| p.entries.pop_front())
                    else {
                        self.pending_user_queue_next = None;
                        break;
                    };
                    if let Some(p) = self.pending_user_queue_next.as_mut() {
                        p.awaiting_store_run_since = None;
                    }
                    self.in_flight_store_queue_wait = None;
                    let is_store = track_uses_store_catalog_id(&entry.track);
                    let has_more = self
                        .pending_user_queue_next
                        .as_ref()
                        .is_some_and(|p| !p.entries.is_empty());
                    if is_store {
                        let _ = self.sync_queue_state();
                    }
                    let pre_store_up_next_len = self.last_up_next_len;
                    match self.dispatch_user_queue_next(&entry.track) {
                        Ok((mode, err_code)) => {
                            if err_code != 0 {
                                self.rollback_undispatched_user_queue_next(
                                    std::slice::from_ref(&entry.track),
                                    entry.cmd_epoch,
                                );
                            } else if mode == "libraryParams" {
                                self.last_up_next_len =
                                    self.last_up_next_len.saturating_add(1);
                            }
                            dispatched.push((mode, err_code));
                            if !has_more {
                                self.pending_user_queue_next = None;
                                if is_store && err_code == 0 {
                                    self.in_flight_store_queue_wait =
                                        Some((Instant::now(), pre_store_up_next_len));
                                }
                                break;
                            }
                            if is_store && err_code == 0 {
                                let wait_mark = Some((Instant::now(), pre_store_up_next_len));
                                self.in_flight_store_queue_wait = wait_mark;
                                if let Some(p) = self.pending_user_queue_next.as_mut() {
                                    p.awaiting_store_run_since = wait_mark;
                                }
                                break;
                            }
                        }
                        Err(e) => {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "延迟 queueNext 派发失败 id={} title='{}': {e}",
                                    entry.track.id, entry.track.name
                                ),
                            );
                            self.rollback_undispatched_user_queue_next(
                                std::slice::from_ref(&entry.track),
                                entry.cmd_epoch,
                            );
                            if !has_more {
                                self.pending_user_queue_next = None;
                                break;
                            }
                        }
                    }
                }
            }
        }
        dispatched
    }

    pub(in crate::am_agent::win) unsafe fn apply_desired_repeat_mode_if_needed(&mut self) {
        let desired_rep = get_desired_repeat_mode();
        if !should_send_repeat_mode_after_play(self.applied_repeat_mode, desired_rep) {
            return;
        }
        if let Ok(resp) = self.exec_playback_cmd(
            self.cmds.set_repeat_mode,
            Some(PlistValue::dict([(
                "repeat",
                PlistValue::String(desired_rep.amp_str().to_string()),
            )])),
        ) {
            if resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0) == 0 {
                self.applied_repeat_mode = Some(desired_rep);
            }
        }
    }

    /// Replaces ONLY `AMPLibraryAgent`'s upcoming queue sections (`manual`/`main`/`AutoPlay`)
    /// without interrupting the currently playing item, using binary-verified
    /// `ClearPlayQueueSection (5035)` with `DeletePlayQueueItems (5034)` fallback, then queues
    /// the deterministic new `runs` via `PendingQueueLater`.
    pub(in crate::am_agent::win) unsafe fn replace_upcoming_queue_in_agent(
        &mut self,
        runs: Vec<PlannedPlaybackSegment>,
        cmd_epoch: u64,
    ) -> Result<(), String> {
        self.pending_queue_later = None;
        self.pending_upcoming_queue_replace = None;
        self.in_flight_store_queue_wait = None;

        let mut all_cleared = true;
        let resp = self.exec_playback_cmd(self.cmds.get_play_queue_state, None)?;
        let q_err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if q_err == 0 {
            let targets = extract_upcoming_queue_clear_targets(&resp);
            let mut fallback_delete_ids: Vec<u64> = Vec::new();
            for target in &targets {
                let clear_params =
                    build_clear_play_queue_section_params(&target.kind, target.virtual_index);
                let cleared = match self
                    .exec_playback_cmd(self.cmds.clear_play_queue_section, Some(clear_params))
                {
                    Ok(c_resp) => {
                        let c_err = c_resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                        if c_err != 0 {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "ClearPlayQueueSection({}, kind={}, idx={}) 返回 err={c_err}，将回退至 DeletePlayQueueItems",
                                    self.cmds.clear_play_queue_section,
                                    target.kind,
                                    target.virtual_index
                                ),
                            );
                        }
                        c_err == 0
                    }
                    Err(e) => {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "ClearPlayQueueSection({}, kind={}, idx={}) 调用失败: {e}",
                                self.cmds.clear_play_queue_section,
                                target.kind,
                                target.virtual_index
                            ),
                        );
                        false
                    }
                };
                if !cleared {
                    all_cleared = false;
                    for &pid in &target.pqi_ids {
                        if !fallback_delete_ids.contains(&pid) {
                            fallback_delete_ids.push(pid);
                        }
                    }
                }
            }
            if !fallback_delete_ids.is_empty() {
                let del_params = build_delete_play_queue_items_params(&fallback_delete_ids);
                match self.exec_playback_cmd(self.cmds.delete_play_queue_items, Some(del_params)) {
                    Ok(d_resp) => {
                        let d_err = d_resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                        if d_err == 0 {
                            all_cleared = true;
                        } else {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "DeletePlayQueueItems({}, count={}) 返回 err={d_err}",
                                    self.cmds.delete_play_queue_items,
                                    fallback_delete_ids.len()
                                ),
                            );
                        }
                    }
                    Err(e) => {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "DeletePlayQueueItems({}, count={}) 调用失败: {e}",
                                self.cmds.delete_play_queue_items,
                                fallback_delete_ids.len()
                            ),
                        );
                    }
                }
            }
        } else {
            all_cleared = false;
        }

        // Keep AMPLibraryAgent's internal shuffle strictly off so it follows our deterministic order.
        let _ = self.exec_playback_cmd(
            self.cmds.set_shuffle_mode,
            Some(PlistValue::dict([(
                "shuffle",
                PlistValue::String("off".to_string()),
            )])),
        );

        if all_cleared {
            self.last_up_next_len = 0;
        }
        if !runs.is_empty() {
            let use_queue_next = !all_cleared && self.started_via_library_params;
            self.pending_queue_later = PendingQueueLater::new_for_live_replace(
                cmd_epoch,
                runs,
                use_queue_next,
                Instant::now(),
            );
            let _ = self.try_flush_pending_queue_later();
        }
        Ok(())
    }

    pub(in crate::am_agent::win) unsafe fn try_flush_pending_upcoming_queue_replace(&mut self) {
        let Some(ref pending) = self.pending_upcoming_queue_replace else {
            return;
        };
        let action = SHARED
            .read()
            .ok()
            .map(|snap| pending.evaluate(&snap, Instant::now()))
            .unwrap_or(PendingQueueLaterAction::Discard);
        match action {
            PendingQueueLaterAction::Discard => {
                self.pending_upcoming_queue_replace = None;
            }
            PendingQueueLaterAction::Wait => {}
            PendingQueueLaterAction::DispatchNext => {
                if let Some(p) = self.pending_upcoming_queue_replace.take() {
                    let _ = self.replace_upcoming_queue_in_agent(p.runs, p.cmd_epoch);
                }
            }
        }
    }

    pub(in crate::am_agent::win) unsafe fn try_flush_all_pending_queues(&mut self) {
        self.try_flush_pending_upcoming_queue_replace();
        let _ = self.try_flush_pending_queue_later();
        let _ = self.try_flush_pending_user_queue_next();
    }

    /// Unified playback & mixed-queue dispatcher shared by `PlayTracks`,
    /// `reload_active_stream_at_position`, `resume_queue_on_fresh_session`, and
    /// seamless `SkipPrevious` on `libraryParams`-started sessions.
    ///
    /// Sends ONLY the primary `plan.initial` segment synchronously and arms
    /// `self.pending_queue_later` for `cmd_epoch` so trailing mixed-queue `queueLater`
    /// runs flush strictly after the primary track settles inside `AMPLibraryAgent`.
    pub(in crate::am_agent::win) unsafe fn start_or_queue_tracks_window(
        &mut self,
        windowed: &[AgentTrackInput],
        rel_selected: usize,
        start_action: &str,
        cmd_epoch: u64,
        on_resolved_library_id: impl FnOnce(&str),
    ) -> Result<WindowStartResult, LibraryResolveError> {
        // Cancel any deferred `queueLater` or user `queueNext` armed by an earlier play epoch before starting anew,
        // rolling back undispatched user queue-next items from `SHARED.queue_tracks` if still on their epoch.
        // Stash any pending live-shuffle upcoming replacement so it is preserved if this start fails.
        let saved_pending_upcoming_replace = self.pending_upcoming_queue_replace.take();
        self.cancel_pending_queue_later();
        let _ = self.cancel_pending_user_queue_next_with_rollback();

        let Some(plan) = plan_window_playback(windowed, rel_selected, get_desired_repeat_mode())
        else {
            self.pending_upcoming_queue_replace = saved_pending_upcoming_replace;
            return Err(LibraryResolveError::NotSynced("无可播放曲目".to_string()));
        };

        let start_res: Result<(PlistValue, Option<String>), LibraryResolveError> = match &plan.initial {
            PlannedPlaybackSegment::Store {
                tracks,
                selected_index,
            } => {
                let params = build_store_start_params(tracks, *selected_index, start_action);
                self.grace_until = Instant::now() + Duration::from_secs(6);
                self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))
                    .map(|resp| (resp, None))
                    .map_err(LibraryResolveError::Transport)
            }
            PlannedPlaybackSegment::Library { tracks } => (|| {
                let chosen = tracks.first().ok_or_else(|| {
                    LibraryResolveError::NotSynced("无可播放曲目".to_string())
                })?;
                let lib_id = self.resolve_cloud_library_item_id(
                    chosen.id.trim(),
                    chosen.kind.as_deref(),
                )?;
                cache_library_item_meta(chosen, &lib_id);
                on_resolved_library_id(&lib_id);

                // `StartLibraryPlayback` strictly requires `items.len() == 1` when `action == "play"`,
                // and reads `"action"`, `"items"`, `"shuffle"`, `"queueAfterID"` from INSIDE `"libraryParams"`.
                let desc = build_library_item_descriptor(&lib_id, chosen.kind.as_deref());
                let params = build_library_playback_params(vec![desc], "play");
                self.grace_until = Instant::now() + Duration::from_secs(6);
                let resp = self
                    .exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))
                    .map_err(LibraryResolveError::Transport)?;
                let play_err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                if play_err != 0 {
                    crate::logger::warn(
                        "AMAgent",
                        &format!(
                            "StartOrQueuePlayback (libraryParams, action=play, id={}, lib_id={lib_id}) 返回 err={play_err}",
                            chosen.id
                        ),
                    );
                } else if start_action == "pause" {
                    let _ = self.exec_playback_cmd(self.cmds.pause, None);
                }
                Ok((resp, Some(lib_id)))
            })(),
        };
        let (resp, chosen_library_item_id) = match start_res {
            Ok(pair) => pair,
            Err(err) => {
                self.pending_upcoming_queue_replace = saved_pending_upcoming_replace;
                return Err(err);
            }
        };

        let initial_err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if initial_err == 0 {
            self.last_queue = windowed.to_vec();
            self.last_queue_pos = rel_selected.min(windowed.len().saturating_sub(1));
            self.started_via_library_params = plan.started_via_library_params;
            self.loaded_queue_prefix_offset = plan.loaded_prefix_offset;
            self.loaded_queue_initial_end_offset = plan.loaded_initial_end_offset;
            if !plan.queue_later.is_empty() {
                self.pending_queue_later = PendingQueueLater::new(
                    cmd_epoch,
                    plan.queue_later,
                    plan.started_via_library_params,
                    Instant::now(),
                );
            }
        } else {
            self.pending_upcoming_queue_replace = saved_pending_upcoming_replace;
        }

        Ok(WindowStartResult {
            response: resp,
            chosen_library_item_id,
            used_library_params: plan.started_via_library_params,
        })
    }

    pub(in crate::am_agent::win) unsafe fn sync_prefs_from_agent(&mut self) -> Result<AudioPrefs, String> {
        let names = [
            "losslessEnabled",
            "streamingAudioQuality",
            "downloadAudioQuality",
            "dolbyAtmosSetting",
            "downloadMultichannelAudio",
            "soundCheckEnabled",
            "crossfadeSongsEnabled",
            "crossfadeSongsSeconds",
        ]
        .into_iter()
        .map(|s| PlistValue::String(s.to_string()))
        .collect();

        let resp = self.exec_playback_cmd(
            self.cmds.get_prefs,
            Some(PlistValue::dict([("[prefNames]", PlistValue::Array(names))])),
        )?;

        let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if err_code != 0 {
            return Err(format!("读取 AMPLibraryAgent 音质配置失败 (err={err_code})"));
        }

        let cur = SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default();
        let next = if let Some(pdict) = resp.get("responseDict").and_then(|d| d.get("prefsDict"))
        {
            AudioPrefs {
                lossless_enabled: plist_bool_or(pdict, "losslessEnabled", cur.lossless_enabled),
                streaming_audio_quality: plist_i64_or(
                    pdict,
                    "streamingAudioQuality",
                    cur.streaming_audio_quality,
                ),
                download_audio_quality: plist_i64_or(
                    pdict,
                    "downloadAudioQuality",
                    cur.download_audio_quality,
                ),
                dolby_atmos_setting: plist_i64_or(
                    pdict,
                    "dolbyAtmosSetting",
                    cur.dolby_atmos_setting,
                ),
                download_multichannel_audio: plist_bool_or(
                    pdict,
                    "downloadMultichannelAudio",
                    cur.download_multichannel_audio,
                ),
                sound_check_enabled: plist_bool_or(
                    pdict,
                    "soundCheckEnabled",
                    cur.sound_check_enabled,
                ),
                crossfade_songs_enabled: plist_bool_or(
                    pdict,
                    "crossfadeSongsEnabled",
                    cur.crossfade_songs_enabled,
                ),
                crossfade_songs_seconds: plist_i64_or(
                    pdict,
                    "crossfadeSongsSeconds",
                    cur.crossfade_songs_seconds,
                ),
                library_location_url: cur.library_location_url,
            }
            .sanitized()
        } else {
            cur
        };

        if let Ok(mut snap) = SHARED.write() {
            snap.prefs = next.clone();
            snap.recompute_current_stream_specs();
        }

        Ok(next)
    }

    pub(in crate::am_agent::win) unsafe fn wait_until_player_seekable(&mut self, max_wait_ms: u64) {
        let start = Instant::now();
        let mut resolved_since: Option<Instant> = None;
        let mut step = 0u32;
        while start.elapsed() < Duration::from_millis(max_wait_ms) {
            if SHARED.read().map(|s| s.can_be_positioned).unwrap_or(false) {
                std::thread::sleep(Duration::from_millis(90));
                return;
            }
            if step % 3 == 2 {
                if let Ok(resp) = self.exec_playback_cmd(self.cmds.get_play_queue_state, None) {
                    let dur = resp
                        .get("responseDict")
                        .and_then(|d| d.get("Sections"))
                        .and_then(PlistValue::as_array)
                        .and_then(|secs| {
                            secs.iter().find(|s| {
                                s.get("kind").and_then(PlistValue::as_str) == Some("current")
                            })
                        })
                        .and_then(|s| s.get("items"))
                        .and_then(PlistValue::as_array)
                        .and_then(|items| items.first())
                        .and_then(|it| it.get("duration"))
                        .and_then(PlistValue::as_f64)
                        .unwrap_or(0.0);
                    if dur > 0.0 {
                        let t0 = *resolved_since.get_or_insert_with(Instant::now);
                        if t0.elapsed() >= Duration::from_millis(520) {
                            return;
                        }
                    }
                }
            }
            step += 1;
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    pub(in crate::am_agent::win) unsafe fn reload_active_stream_at_position(&mut self) {
        let reload_ctx = SHARED.read().ok().and_then(|snap| {
            if !snap.active {
                return None;
            }
            let aid = snap.adam_id.clone()?;
            if aid.is_empty() {
                return None;
            }
            Some((
                aid,
                snap.requested_track_id.clone(),
                snap.requested_library_item_id.clone(),
                snap.current_position_sec(),
                snap.status == "Playing",
                snap.volume,
                snap.title.clone(),
                snap.artist.clone(),
                snap.album.clone(),
                snap.duration_sec,
                snap.artwork_url.clone(),
            ))
        });

        let Some((
            aid,
            req_id,
            req_lib_id,
            resume_sec,
            was_playing,
            cur_vol,
            title,
            artist,
            album,
            dur,
            art,
        )) = reload_ctx
        else {
            return;
        };

        // Cancel deferred queue work and roll back any undispatched user "Play Next" entries
        // BEFORE snapshotting `self.last_queue` or advancing `cmd_epoch`, so a failed reload can
        // never strand a phantom track in `SHARED.queue_tracks`.
        self.cancel_pending_queue_later();
        if self.cancel_pending_user_queue_next_with_rollback() > 0 {
            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            crate::audio_viz::wake_registered_ui_window();
        }

        let (queue_tracks, selected_idx) = if let Some(pos) = find_track_pos_in_queue(
            &self.last_queue,
            Some(aid.as_str()),
            req_id.as_deref(),
            req_id.as_deref(),
            req_lib_id.as_deref(),
            &self.cloud_lib_id_cache,
        ) {
            (self.last_queue.clone(), pos)
        } else {
            let is_numeric = crate::am_api::is_apple_catalog_numeric_id(&aid);
            let fallback_track = AgentTrackInput {
                id: req_id.unwrap_or_else(|| aid.clone()),
                catalog_id: is_numeric.then_some(aid),
                kind: Some("song".to_string()),
                name: title,
                artist_name: artist,
                album_name: album,
                duration_sec: dur,
                artwork_url: art,
                audio_traits: Vec::new(),
            };
            (vec![fallback_track], 0)
        };

        let action_str = if was_playing { "play" } else { "pause" };
        let target_sec = resume_sec.max(0.0);
        let reload_cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut snap) = SHARED.write() {
            // Preserve an existing `transition_from_pqi` guard if a prior switch is still unsettled
            // (e.g. `snap.pqi_id` already advanced to a connecting placeholder) so delayed callbacks
            // from the original outgoing track stay filtered.
            snap.transition_from_pqi = snap.transition_from_pqi.or(snap.pqi_id);
            snap.pending_play_tracks = true;
            snap.cmd_epoch = reload_cmd_ep;
            snap.resolved_epoch = 0;
            snap.settled_play_epoch = 0;
            snap.can_be_positioned = false;
            snap.pending_reload_seek = (target_sec > 0.4).then_some(target_sec);
        }

        // Mute during stream re-negotiation with an unconditional RAII volume-restore guard so
        // COM errors or early returns can NEVER leave `AMPLibraryAgent` muted at `0.0`!
        struct ReloadVolumeRestoreGuard<'a> {
            sess: &'a mut AgentSession,
            restore_vol: f64,
            restored: bool,
        }
        impl<'a> ReloadVolumeRestoreGuard<'a> {
            unsafe fn restore_now(&mut self) {
                if !self.restored {
                    self.restored = true;
                    let v = self.restore_vol.clamp(0.0, 1.0);
                    if self
                        .sess
                        .exec_playback_cmd(
                            self.sess.cmds.set_volume,
                            Some(PlistValue::dict([("volume", PlistValue::Real(v))])),
                        )
                        .is_err()
                    {
                        std::thread::sleep(Duration::from_millis(40));
                        let _ = self.sess.exec_playback_cmd(
                            self.sess.cmds.set_volume,
                            Some(PlistValue::dict([("volume", PlistValue::Real(v))])),
                        );
                    }
                }
            }
        }
        impl<'a> Drop for ReloadVolumeRestoreGuard<'a> {
            fn drop(&mut self) {
                unsafe {
                    self.restore_now();
                }
                if let Ok(mut snap) = SHARED.write() {
                    snap.pending_reload_seek = None;
                }
            }
        }

        let _ = self.exec_playback_cmd(
            self.cmds.set_volume,
            Some(PlistValue::dict([("volume", PlistValue::Real(0.0))])),
        );
        let mut vol_guard = ReloadVolumeRestoreGuard {
            sess: self,
            restore_vol: cur_vol,
            restored: false,
        };

        vol_guard.sess.grace_until = Instant::now() + Duration::from_secs(6);
        if let Ok(started) = vol_guard.sess.start_or_queue_tracks_window(
            &queue_tracks,
            selected_idx,
            action_str,
            reload_cmd_ep,
            |_| {},
        ) {
            if started
                .response
                .get("err")
                .and_then(PlistValue::as_i64)
                .unwrap_or(0)
                == 0
            {
                vol_guard.sess.apply_desired_repeat_mode_if_needed();
                if target_sec > 0.4 {
                    vol_guard.sess.wait_until_player_seekable(2_800);
                    let _ = vol_guard.sess.exec_playback_cmd(
                        vol_guard.sess.cmds.set_position,
                        Some(PlistValue::dict([(
                            "currentTime",
                            PlistValue::Real(target_sec),
                        )])),
                    );
                }
                vol_guard.restore_now();
                if let Ok(mut snap) = SHARED.write() {
                    snap.pqi_id = None;
                    snap.pending_reload_seek = None;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.scrubber_indeterminate = false;
                    snap.desired_playing = was_playing;
                    snap.play_btn_shows_pause = was_playing;
                    snap.anchor_pos_sec = target_sec;
                    snap.anchor_instant = was_playing.then(Instant::now);
                    snap.status = if was_playing {
                        "Playing".to_string()
                    } else {
                        "Paused".to_string()
                    };
                }
            }
        }
        drop(vol_guard);
    }

    pub(in crate::am_agent::win) unsafe fn apply_prefs_to_agent(&mut self, prefs: AudioPrefs) -> Result<AudioPrefs, String> {
        let prev = SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default();
        let clean = prefs.sanitized();
        let stream_tier_changed = prev.lossless_enabled != clean.lossless_enabled
            || prev.streaming_audio_quality != clean.streaming_audio_quality
            || prev.dolby_atmos_setting != clean.dolby_atmos_setting;

        let prefs_dict = PlistValue::dict([
            ("losslessEnabled", PlistValue::Bool(clean.lossless_enabled)),
            (
                "streamingAudioQuality",
                PlistValue::Int(clean.streaming_audio_quality),
            ),
            (
                "downloadAudioQuality",
                PlistValue::Int(clean.download_audio_quality),
            ),
            (
                "dolbyAtmosSetting",
                PlistValue::Int(clean.dolby_atmos_setting),
            ),
            (
                "downloadMultichannelAudio",
                PlistValue::Bool(clean.download_multichannel_audio),
            ),
            (
                "soundCheckEnabled",
                PlistValue::Bool(clean.sound_check_enabled),
            ),
            (
                "crossfadeSongsEnabled",
                PlistValue::Bool(clean.crossfade_songs_enabled),
            ),
            (
                "crossfadeSongsSeconds",
                PlistValue::Int(clean.crossfade_songs_seconds),
            ),
        ]);

        let resp = self.exec_playback_cmd(
            self.cmds.set_prefs,
            Some(PlistValue::dict([("prefsDict", prefs_dict)])),
        )?;
        let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if err_code != 0 {
            return Err(format!("写入 AMPLibraryAgent 音质配置失败 (err={err_code})"));
        }

        let synced = self.sync_prefs_from_agent()?;
        if stream_tier_changed {
            self.reload_active_stream_at_position();
        }
        Ok(synced)
    }

    pub(in crate::am_agent::win) unsafe fn sync_queue_state(&mut self) -> Result<(), String> {
        self.sync_queue_state_inner(false).map(|_| ())
    }

    pub(in crate::am_agent::win) unsafe fn sync_queue_state_inner(
        &mut self,
        collect_live_tracks: bool,
    ) -> Result<Option<LiveQueueSnapshot>, String> {
        let resp = self.exec_playback_cmd(self.cmds.get_play_queue_state, None)?;
        let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if err_code != 0 {
            crate::logger::warn(
                "amp_compat",
                &format!(
                    "GetPlayQueueState ({}) returned err={err_code}",
                    self.cmds.get_play_queue_state
                ),
            );
            return Ok(None);
        }
        let Some(resp_dict) = resp.get("responseDict") else {
            return Ok(None);
        };
        let Some(sections) = resp_dict.get("Sections").and_then(PlistValue::as_array) else {
            return Ok(None);
        };

        let mut current_item: Option<&PlistValue> = None;
        let mut up_next_items_raw: Vec<&PlistValue> = Vec::new();
        let mut up_next_count: usize = 0;
        for sec in sections {
            let kind = sec.get("kind").and_then(PlistValue::as_str).unwrap_or("");
            let items = sec
                .get("items")
                .and_then(PlistValue::as_array)
                .unwrap_or(&[]);
            if kind == "current" {
                current_item = items.first();
            } else if matches!(
                kind,
                "manual" | "main" | "upNext" | "next" | "queued" | "upcoming"
            ) {
                up_next_count = up_next_count.saturating_add(items.len());
                if collect_live_tracks {
                    up_next_items_raw.extend(items.iter());
                }
            }
        }
        self.last_up_next_len = up_next_count;

        let mut mismatch_to_log: Option<MismatchLogRecord> = None;
        let mut should_wake = false;
        let mut need_onset_reset = false;
        let mut observed_queue_pos: Option<usize> = None;
        let mut live_snapshot: Option<LiveQueueSnapshot> = None;
        {
            let Ok(mut snap) = SHARED.write() else {
                return Ok(None);
            };

            if let Some(item) = current_item {
                let pqi_id = item.get("pqiID").and_then(PlistValue::as_u64);
                let item_desc = item.get("descriptor").cloned();
                let item_ids = extract_track_identities_from_desc(item_desc.as_ref());
                let adam_id = item_ids.primary_id.clone();
                let cloud_id = item_ids.cloud_universal_id.as_deref();
                let lib_id = item_ids.library_item_id.as_deref();
                let dur = item.get("duration").and_then(PlistValue::as_f64).unwrap_or(0.0);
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

                let is_stale_outgoing = pqi_id.is_some()
                    && snap.transition_from_pqi == pqi_id
                    && snap
                        .track_started_at
                        .is_none_or(|t0| t0.elapsed() < OUTGOING_PQI_GUARD_MAX_AGE)
                    && snap.pending_play_tracks;
                if is_stale_outgoing {
                    return Ok(None);
                }

                let line1_opt = (!line1.is_empty()).then_some(line1.as_str());
                let line2_artist = (!line2.is_empty()).then(|| {
                    line2
                        .split_once(" — ")
                        .map(|(ar, _)| ar)
                        .unwrap_or(line2.as_str())
                });
                let queue_item_is_placeholder = snap.is_unsettled_placeholder_metadata(
                    adam_id.as_deref(),
                    line1_opt,
                    line2_artist,
                );
                let settled_adam_id = (!queue_item_is_placeholder)
                    .then_some(adam_id.as_ref())
                    .flatten();

                if !queue_item_is_placeholder {
                    if let Some(desc) = item_desc {
                        snap.current_descriptor = Some(desc);
                    }
                }

                if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                    adam_id.as_deref(),
                    cloud_id,
                    lib_id,
                    line1_opt,
                    line2_artist,
                    pqi_id,
                    "sync_queue_state",
                ) {
                    mismatch_to_log = Some(rec);
                    should_wake = true;
                }
                snap.clear_skip_expectation_if_track_changed(
                    pqi_id,
                    settled_adam_id.map(String::as_str),
                );

                let expected_req_id = snap.requested_track_id.clone();
                let expected_lib_id = snap.requested_library_item_id.clone();

                if snap.pending_play_tracks {
                let mut switched_unaliased = false;
                if let (Some(ref prev_aid), Some(resolved_aid)) =
                    (&snap.adam_id.clone(), settled_adam_id)
                {
                    if prev_aid != resolved_aid {
                        let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                            if let Some(meta) = snap.track_cache.get(prev_aid).cloned() {
                                if should_alias_cached_track_meta_with_identities(
                                    prev_aid,
                                    resolved_aid,
                                    &meta,
                                    line1_opt,
                                    line2_artist,
                                    cloud_id,
                                    lib_id,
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
                        switched_unaliased = !aliased;
                    }
                }
                if pqi_id.is_some() {
                    snap.pqi_id = pqi_id;
                }
                if let Some(resolved_aid) = settled_adam_id {
                    snap.adam_id = Some(resolved_aid.clone());
                    if switched_unaliased {
                        if let Some(meta) = snap
                            .track_cache
                            .get_cloned_touch(resolved_aid)
                            .or_else(|| {
                                cloud_id.and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                            })
                            .or_else(|| {
                                lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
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
                        } else if line1_opt.is_some_and(|t| t != snap.title) {
                            snap.artwork_url = None;
                            snap.audio_quality = None;
                        }
                    }
                }
                if dur > 0.0 && snap.duration_sec <= 0.0 {
                    snap.duration_sec = dur;
                }
                if !queue_item_is_placeholder {
                    snap.transition_from_pqi = None;
                    snap.pending_play_tracks = false;
                    snap.resolved_epoch = snap.cmd_epoch.max(1);
                }
                snap.active = true;
                snap.recompute_current_stream_specs();
                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            } else {
                let recently_started = snap
                    .track_started_at
                    .is_some_and(|t0| t0.elapsed() < Duration::from_secs(6));
                let pqi_switched =
                    pqi_id.is_some() && snap.pqi_id.is_some() && snap.pqi_id != pqi_id;
                let aid_switched_without_pqi = !queue_item_is_placeholder
                    && pqi_id.is_none()
                    && settled_adam_id.is_some()
                    && snap.adam_id.as_ref() != settled_adam_id
                    && !recently_started;
                let track_changed = pqi_switched || aid_switched_without_pqi;

                let mut aid_switched_unaliased = false;
                if snap.pqi_id.is_none() && pqi_id.is_some() && recently_started {
                    if let (Some(ref prev_aid), Some(resolved_aid)) =
                        (&snap.adam_id.clone(), settled_adam_id)
                    {
                        if prev_aid != resolved_aid {
                            let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                if let Some(meta) = snap.track_cache.get(prev_aid).cloned() {
                                    if should_alias_cached_track_meta_with_identities(
                                        prev_aid,
                                        resolved_aid,
                                        &meta,
                                        line1_opt,
                                        line2_artist,
                                        cloud_id,
                                        lib_id,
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
                            aid_switched_unaliased = !aliased;
                        }
                    }
                }

                snap.pqi_id = pqi_id;
                if snap.pending_play_tracks {
                    if !queue_item_is_placeholder {
                        snap.pending_play_tracks = false;
                        snap.transition_from_pqi = None;
                        snap.requested_track_id = None;
                        snap.requested_library_item_id = None;
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                    }
                    snap.duration_sec = if dur > 0.0 { dur } else { snap.duration_sec };
                } else if track_changed {
                    let keep_playing = snap.desired_playing || snap.status == "Playing";
                    snap.desired_playing = keep_playing;
                    snap.anchor_pos_sec = 0.0;
                    snap.awaiting_audio_onset = keep_playing;
                    snap.onset_playing_confirmed_at = None;
                    snap.anchor_instant = None;
                    snap.track_started_at = Some(Instant::now());
                    snap.play_btn_shows_pause = keep_playing;
                    snap.status = if keep_playing {
                        need_onset_reset = true;
                        snap.audio_onset_watch_epoch = 0;
                        "Playing".to_string()
                    } else {
                        snap.audio_onset_watch_epoch = 0;
                        "Paused".to_string()
                    };
                    if !queue_item_is_placeholder {
                        snap.transition_from_pqi = None;
                    }
                    snap.live_agent_sample_rate = None;
                    snap.live_agent_bit_depth = None;
                    snap.live_agent_format = None;
                    if !queue_item_is_placeholder {
                        snap.requested_track_id = cloud_id.map(str::to_string);
                        snap.requested_library_item_id = lib_id.map(str::to_string);
                        snap.duration_sec = if dur > 0.0 { dur } else { 0.0 };
                        snap.artwork_url = None;
                        snap.audio_quality = None;
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                    }
                } else if !queue_item_is_placeholder && snap.resolved_epoch == 0 && pqi_id.is_some() {
                    snap.transition_from_pqi = None;
                    snap.resolved_epoch = snap
                        .cmd_epoch
                        .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                        .max(1);
                }
                snap.active = true;
                if !queue_item_is_placeholder && snap.status == "Stopped" {
                    snap.status = "Paused".to_string();
                }

                let lookup_aid = settled_adam_id.or(snap.adam_id.as_ref()).cloned();
                let cached = lookup_aid
                    .as_deref()
                    .and_then(|id| snap.track_cache.get_cloned_touch(id))
                    .or_else(|| {
                        (!queue_item_is_placeholder)
                            .then_some(cloud_id)
                            .flatten()
                            .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                    })
                    .or_else(|| {
                        (!queue_item_is_placeholder)
                            .then_some(lib_id)
                            .flatten()
                            .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                    });

                if let Some(aid) = settled_adam_id {
                    if let Some(ref meta) = cached {
                        if !snap.track_cache.contains_key(aid) {
                            snap.track_cache.insert(aid.clone(), meta.clone());
                        }
                    }
                    snap.adam_id = Some(aid.clone());
                } else if !queue_item_is_placeholder
                    && track_changed
                    && !line1.is_empty()
                    && line1 != snap.title
                {
                    snap.adam_id = None;
                }
                if let Some(meta) = cached {
                    if !meta.title.is_empty() {
                        snap.title = meta.title;
                    } else if !queue_item_is_placeholder && !line1.is_empty() {
                        snap.title = line1;
                    }
                    snap.artist = meta.artist;
                    snap.album = meta.album;
                    snap.artwork_url = meta.artwork_url;
                    snap.audio_quality = meta.audio_quality;
                    snap.duration_sec = if dur > 0.0 { dur } else { meta.duration_sec };
                } else if !queue_item_is_placeholder {
                    if aid_switched_unaliased {
                        snap.artwork_url = None;
                        snap.audio_quality = None;
                    }
                    if !line1.is_empty() {
                        snap.title = line1;
                    }
                    if !line2.is_empty() {
                        if let Some((ar, al)) = line2.split_once(" — ") {
                            snap.artist = ar.to_string();
                            snap.album = al.to_string();
                        } else {
                            snap.artist = line2;
                        }
                    }
                    if dur > 0.0 {
                        snap.duration_sec = dur;
                    }
                }
                snap.recompute_current_stream_specs();
                if track_changed {
                    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                }
            }
            if !queue_item_is_placeholder
                && pqi_id.is_some()
                && snap.transition_from_pqi.is_none()
                && !snap.pending_play_tracks
            {
                let ep = snap.cmd_epoch.max(1);
                if snap.settled_play_epoch < ep {
                    snap.settled_play_epoch = ep;
                }
            }
            if !queue_item_is_placeholder {
                observed_queue_pos = find_track_pos_in_queue(
                    &self.last_queue,
                    item_ids.primary_id.as_deref(),
                    cloud_id,
                    snap.requested_track_id.as_deref(),
                    lib_id.or(snap.requested_library_item_id.as_deref()),
                    &self.cloud_lib_id_cache,
                );
            }
            if collect_live_tracks {
                let cur_track = parse_queue_item_plist_to_track(
                    item,
                    &snap.track_cache,
                    &snap.track_traits_cache,
                );
                let up_next_tracks = up_next_items_raw
                    .iter()
                    .filter_map(|it| {
                        parse_queue_item_plist_to_track(
                            it,
                            &snap.track_cache,
                            &snap.track_traits_cache,
                        )
                    })
                    .collect();
                live_snapshot = Some(LiveQueueSnapshot {
                    current: cur_track,
                    up_next: up_next_tracks,
                });
            }
        } else if Instant::now() > self.grace_until && snap.active {
            snap.active = false;
            snap.desired_playing = false;
            snap.awaiting_audio_onset = false;
            snap.onset_playing_confirmed_at = None;
            snap.audio_onset_watch_epoch = 0;
            snap.status = "Stopped".to_string();
            snap.anchor_pos_sec = 0.0;
            snap.anchor_instant = None;
            snap.pqi_id = None;
            snap.settled_play_epoch = 0;
            snap.requested_library_item_id = None;
            snap.stream_specs = None;
            snap.pending_expectation = None;
            crate::audio_viz::clear_amp_agent_audio_onset_watch();
        }
        }

        if need_onset_reset {
            let onset_ep = crate::audio_viz::reset_amp_agent_audio_onset();
            if let Ok(mut snap) = SHARED.write() {
                if snap.awaiting_audio_onset
                    && snap.desired_playing
                    && snap.audio_onset_watch_epoch == 0
                {
                    snap.audio_onset_watch_epoch = onset_ep;
                }
            }
        }

        if let Some(pos) = observed_queue_pos {
            self.last_queue_pos = pos;
        }

        if let Some(rec) = mismatch_to_log {
            log_playback_mismatch(&rec);
        }
        if should_wake {
            bump_state_seq();
            crate::audio_viz::wake_registered_ui_window();
        }

        Ok(live_snapshot)
    }

    pub(in crate::am_agent::win) unsafe fn resume_queue_on_fresh_session(
        &mut self,
        preferred_aid: Option<&str>,
        preferred_req_id: Option<&str>,
        resume_sec: f64,
    ) -> Result<PlistValue, String> {
        let queue = if !self.last_queue.is_empty() {
            self.last_queue.clone()
        } else {
            SHARED
                .read()
                .ok()
                .map(|s| {
                    let all = &s.queue_tracks;
                    if all.is_empty() {
                        return Vec::new();
                    }
                    let anchor = find_track_pos_in_queue(
                        all,
                        preferred_aid,
                        preferred_req_id,
                        preferred_req_id,
                        s.requested_library_item_id.as_deref(),
                        &self.cloud_lib_id_cache,
                    )
                    .unwrap_or(0);
                    let (win, _) = slice_playback_window(all, anchor);
                    win.to_vec()
                })
                .unwrap_or_default()
        };
        if queue.is_empty() {
            return self.exec_playback_cmd(self.cmds.play, None);
        }
        let selected_idx = find_track_pos_in_queue(
            &queue,
            preferred_aid,
            preferred_req_id,
            preferred_req_id,
            None,
            &self.cloud_lib_id_cache,
        )
        .unwrap_or(0);
        let resume_cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut snap) = SHARED.write() {
            snap.transition_from_pqi = snap.pqi_id;
            snap.pending_play_tracks = true;
            snap.cmd_epoch = resume_cmd_ep;
            snap.resolved_epoch = 0;
            snap.settled_play_epoch = 0;
        }
        let started = self
            .start_or_queue_tracks_window(&queue, selected_idx, "play", resume_cmd_ep, |_| {})
            .map_err(LibraryResolveError::into_message)?;
        let resp = started.response;
        if resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0) == 0 {
            self.apply_desired_repeat_mode_if_needed();
            if resume_sec > 1.5 {
                self.wait_until_player_seekable(2_400);
                let _ = self.exec_playback_cmd(
                    self.cmds.set_position_with_confirmation,
                    Some(PlistValue::dict([("currentTime", PlistValue::Real(resume_sec))])),
                );
            }
        }
        Ok(resp)
    }

    pub(in crate::am_agent::win) unsafe fn release_com_resources(&mut self, full_shutdown: bool) {
        self.cancel_pending_queue_later();
        if full_shutdown {
            let _ = self.cancel_pending_user_queue_next_with_rollback();
        } else {
            self.cancel_pending_user_queue_next();
        }
        if self.lib.is_null() {
            return;
        }
        let lib = self.lib;
        if full_shutdown {
            let _ = self.exec_playback_cmd(self.cmds.stop, None);
        }
        if self.pbcb_tok.value != 0 {
            let tok = self.pbcb_tok;
            self.pbcb_tok.value = 0;
            let _ = ((*(*lib).lp_vtbl).remove_playback_event_with_callback_handler)(lib, tok);
        }
        if self.pb_tok.value != 0 {
            let tok = self.pb_tok;
            self.pb_tok.value = 0;
            let _ = ((*(*lib).lp_vtbl).remove_playback_event_handler)(lib, tok);
        }
        if full_shutdown {
            let mut dummy: i32 = 0;
            if self.client_id != 0 {
                let _ = ((*(*lib).lp_vtbl).close_domains_for_client_id)(
                    lib,
                    self.client_id,
                    &mut dummy,
                );
            }
            let _ = ((*(*lib).lp_vtbl).media_app_quitting)(lib, &mut dummy);
            let _ = ((*(*lib).lp_vtbl).cleanup)(lib, self.my_pid, &mut dummy);
        }
        // Clear `ACTIVE_LIB_LOCK` BEFORE `release(lib)` so `pbcb_invoke` can never observe a
        // dangling proxy pointer.
        clear_active_lib_ptr_if_matches(lib);
        self.lib = null_mut();
        let _ = ((*(*lib).lp_vtbl).release)(lib);
    }

    pub(in crate::am_agent::win) unsafe fn shutdown(mut self) {
        self.release_com_resources(true);

        LAST_KNOWN_CONNECTED.store(false, Ordering::Release);
        LAST_KNOWN_ACTIVE.store(false, Ordering::Release);
        if let Ok(mut snap) = SHARED.write() {
            snap.connected = false;
            snap.active = false;
            snap.desired_playing = false;
            snap.awaiting_audio_onset = false;
            snap.onset_playing_confirmed_at = None;
            snap.audio_onset_watch_epoch = 0;
            snap.status = "Stopped".to_string();
            snap.agent_pid = None;
            snap.anchor_pos_sec = 0.0;
            snap.anchor_instant = None;
            snap.pqi_id = None;
            snap.settled_play_epoch = 0;
            snap.pending_expectation = None;
        }
        crate::audio_viz::clear_amp_agent_audio_onset_watch();
    }
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        unsafe {
            self.release_com_resources(false);
        }
    }
}

pub(in crate::am_agent::win) unsafe fn try_complete_audio_onset_from_meter() -> bool {
    let (onset_ep, fallback_ready) = SHARED
        .read()
        .ok()
        .map(|s| {
            let waiting = s.awaiting_audio_onset && s.desired_playing;
            let fb = waiting
                && s.status == "Playing"
                && s.play_btn_shows_pause
                && !s.scrubber_indeterminate
                && s.can_be_positioned
                && s.onset_playing_confirmed_at
                    .is_some_and(|t0| t0.elapsed() >= AUDIO_ONSET_FALLBACK_TIMEOUT);
            (if waiting { s.audio_onset_watch_epoch } else { 0 }, fb)
        })
        .unwrap_or((0, false));
    let meter_ready =
        onset_ep != 0 && crate::audio_viz::has_amp_agent_audio_onset_since(onset_ep);
    if !meter_ready && !fallback_ready {
        return false;
    }
    let mut promoted = false;
    if let Ok(mut snap) = SHARED.write() {
        let fb_still_ready = fallback_ready
            && snap.status == "Playing"
            && snap.play_btn_shows_pause
            && !snap.scrubber_indeterminate
            && snap.can_be_positioned
            && snap
                .onset_playing_confirmed_at
                .is_some_and(|t0| t0.elapsed() >= AUDIO_ONSET_FALLBACK_TIMEOUT);
        if snap.awaiting_audio_onset && snap.desired_playing && (meter_ready || fb_still_ready)
        {
            snap.awaiting_audio_onset = false;
            snap.onset_playing_confirmed_at = None;
            snap.scrubber_indeterminate = false;
            snap.play_btn_shows_pause = true;
            snap.status = "Playing".to_string();
            snap.active = true;
            if snap.anchor_instant.is_none() {
                snap.anchor_instant = Some(Instant::now());
            }
            if snap.resolved_epoch == 0 {
                snap.resolved_epoch = snap
                    .cmd_epoch
                    .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                    .max(1);
            }
            promoted = true;
        }
    }
    if promoted {
        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
        crate::audio_viz::wake_registered_ui_window();
    }
    promoted
}
