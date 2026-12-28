#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    if bob_app_lib::worker_entry() {
        return;
    }
    if bob_app_lib::portable::maybe_handle_uninstall_cli() {
        return;
    }
    bob_app_lib::portable::configure_portable_env_early();
    bob_app_lib::run();
}
