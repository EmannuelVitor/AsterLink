#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod autosync;
mod chat;
mod commands;
mod desktop;
mod health;
mod party;
mod state;

use std::time::Duration;
use tauri::webview::PageLoadEvent;
use tauri::Manager;

/// A lista de mods de um jogo passa de 600 MB: não fica na memória à toa.
fn release_idle_lists(app: tauri::AppHandle) {
    const MINUTE: Duration = Duration::from_secs(60);
    std::thread::spawn(move || loop {
        std::thread::sleep(MINUTE);
        app.state::<state::AppState>().release_indexes(5 * MINUTE);
    });
}

fn main() {
    let mut builder = tauri::Builder::default();
    // Com a janela na bandeja, abrir o atalho de novo só a traz de volta. Cópias
    // de teste (MODLINK_DATA_DIR) ficam de fora, para rodar ao lado da instalada.
    if std::env::var_os("MODLINK_DATA_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desktop::open_window(app)
        }));
    }
    builder
        // A janela nasce escondida e só aparece com a página pronta: antes disso
        // o WebView mostra branco.
        .on_page_load(|webview, page| {
            if page.event() == PageLoadEvent::Finished {
                let _ = webview.window().show();
            }
        })
        .setup(|app| {
            let state = state::AppState::start(app.handle().clone())?;
            app.manage(state);
            autosync::start(app.handle().clone());
            party::start(app.handle().clone());
            activity::start(app.handle().clone());
            desktop::start(app.handle())?;
            release_idle_lists(app.handle().clone());
            Ok(())
        })
        .on_window_event(desktop::window_event)
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::save_settings,
            commands::set_preferences,
            commands::notify,
            commands::reconnect,
            commands::list_games,
            commands::set_game_dir,
            commands::game_art,
            commands::profiles,
            commands::create_profile,
            commands::delete_profile,
            commands::rename_profile,
            commands::modpacks,
            commands::community_invites,
            commands::installed,
            commands::search,
            commands::refresh_mods,
            commands::install_mod,
            commands::mod_versions,
            commands::update_all,
            commands::install_local,
            commands::uninstall,
            commands::set_enabled,
            commands::play,
            commands::import_code,
            commands::export_code,
            commands::config_files,
            commands::config_open,
            commands::config_save_values,
            commands::config_save_text,
            commands::network,
            commands::my_code,
            commands::my_card,
            commands::save_card,
            commands::add_code,
            commands::answer_request,
            commands::unfriend,
            commands::probe,
            commands::friend_packs,
            commands::friend_mods,
            commands::profile_info,
            commands::set_shared,
            commands::set_community,
            commands::follow_pack,
            commands::stop_following,
            commands::set_auto_sync,
            commands::copy_profile,
            commands::sync_profile,
            commands::check_update,
            commands::install_update,
            commands::open_url,
            commands::open_folder,
            party::party_screen,
            party::party_create,
            party::party_invite,
            party::party_accept,
            party::party_decline,
            party::party_code,
            party::party_leave,
            party::party_retry,
            party::party_open,
            party::party_enter,
            party::party_start_anyway,
            chat::chat_open,
            chat::chat_send,
            chat::chat_clear,
            chat::suggestions,
            chat::gif_search,
        ])
        .build(tauri::generate_context!())
        .expect("não foi possível abrir o ASTERLINK")
        .run(|app, event| {
            // Fechando o app, os convidados ficam sabendo na hora.
            if let tauri::RunEvent::Exit = event {
                if let Ok(node) = &app.state::<state::AppState>().network {
                    node.leave_party();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    /// Lançar uma versão sem escrever as novidades dela deixaria o aviso mudo.
    #[test]
    fn as_novidades_sao_as_desta_versao() {
        let news = include_str!("../../ui/news.js");
        let version = format!("version: \"{}\"", env!("CARGO_PKG_VERSION"));
        assert!(news.contains(&version), "falta escrever as novidades em ui/news.js");
    }
}
