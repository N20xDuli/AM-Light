use super::*;

pub fn is_agent_active() -> bool {
    false
}
pub fn is_agent_connected() -> bool {
    false
}
pub fn get_playback_state() -> SmtcState {
    SmtcState::default()
}
pub fn get_agent_status() -> AgentStatus {
    AgentStatus::default()
}
pub fn ensure_agent_connected() -> Result<AgentStatus, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn get_audio_prefs(_connect_if_needed: bool) -> Result<AudioPrefs, String> {
    Ok(AudioPrefs::default())
}
pub fn set_audio_prefs(_prefs: AudioPrefs) -> Result<AudioPrefs, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn control_downloads_queue(_pause: bool) -> Result<(), String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn play_tracks(
    _tracks: Vec<AgentTrackInput>,
    _start_index: usize,
) -> Result<SmtcState, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn jump_to_queue_index(_index: usize) -> Result<SmtcState, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn queue_next_track(_track: AgentTrackInput) -> Result<SmtcState, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn set_shuffle_mode(enabled: bool) -> Result<SmtcState, String> {
    set_desired_shuffle(enabled);
    Ok(SmtcState::default())
}
pub fn set_repeat_mode(mode: RepeatMode) -> Result<SmtcState, String> {
    set_desired_repeat_mode(mode);
    Ok(SmtcState::default())
}
pub fn control(_action: &str, _value: Option<f64>) -> Result<SmtcState, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn notify_optimistic_pause() {}
pub fn clear_optimistic_pause() {}
pub fn save_agent_log(_folder: &str, _filename: &str) -> Result<String, String> {
    Err("仅支持 Windows 平台".to_string())
}
pub fn get_store_lyrics_via_agent(
    _adam_id: &str,
    _connect_if_needed: bool,
) -> Result<Option<(String, bool)>, String> {
    Ok(None)
}
pub fn ensure_single_ui_instance_or_focus() -> bool {
    true
}
pub fn show_fatal_error_dialog(msg: &str) {
    eprintln!("AM Light fatal error: {msg}");
}
pub fn inspect_and_log_command_table(
    _connect_if_needed: bool,
) -> Result<crate::amp_compat::AmpCompatReport, String> {
    let (report, full_cmds) = crate::amp_compat::resolve_compat_report_for_pid(None);
    if let Ok(mut snap) = SHARED.write() {
        snap.compat_report = Some(report.clone());
    }
    crate::amp_compat::dump_command_table_to_log(&report, full_cmds.as_ref());
    Ok(report)
}
pub fn disconnect_agent() -> Result<(), String> {
    Ok(())
}
pub use crate::viz_support::{com_security_init_hr, init_process_com_security};
pub fn playback_event_count() -> u64 {
    0
}
pub fn playback_reg_diagnostics() -> (i32, i32, u64) {
    (0, 0, 0)
}
pub fn query_playback_delegate_iid(
    _data1: u32,
    _data2: u16,
    _data3: u16,
    _data4: [u8; 8],
) -> i32 {
    0
}
pub fn dispatch_playback_event_plist(_plist: &PlistValue) {}
