#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autosync;
mod commands;
mod state;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let state = state::AppState::start(app.handle().clone())?;
            app.manage(state);
            autosync::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::save_settings,
            commands::reconnect,
            commands::list_games,
            commands::set_game_dir,
            commands::game_art,
            commands::profiles,
            commands::create_profile,
            commands::delete_profile,
            commands::installed,
            commands::search,
            commands::refresh_mods,
            commands::install_mod,
            commands::update_all,
            commands::install_local,
            commands::uninstall,
            commands::set_enabled,
            commands::play,
            commands::import_code,
            commands::network,
            commands::my_code,
            commands::my_card,
            commands::save_card,
            commands::add_code,
            commands::answer_request,
            commands::unfriend,
            commands::probe,
            commands::friend_packs,
            commands::profile_info,
            commands::set_shared,
            commands::follow_pack,
            commands::stop_following,
            commands::set_auto_sync,
            commands::copy_profile,
            commands::sync_profile,
            commands::check_update,
            commands::install_update,
            commands::open_url,
            commands::open_folder,
        ])
        .run(tauri::generate_context!())
        .expect("não foi possível abrir o ASTERLINK");
}
