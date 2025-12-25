// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ssh;
mod keys;
mod setup;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            ssh::test_connection,
            ssh::execute_command,
            keys::generate_ssh_key,
            keys::save_ssh_keys_locally,
            keys::get_ssh_config_from_hostname,
            setup::setup_server_command,
            setup::install_docker_swarm_command,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

