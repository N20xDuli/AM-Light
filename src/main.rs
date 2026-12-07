#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    am_light_lib::logger::init();
    if am_light_lib::updater::try_launch_pending_silent_update_on_startup(env!(
        "CARGO_PKG_VERSION"
    )) {
        return;
    }
    am_light_lib::run()
}
