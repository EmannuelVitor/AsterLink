//! Instalador do ASTERLINK: uma janela com o visual do app por cima do NSIS,
//! que roda calado. Com `/S` (o botão "Atualizar") não há janela nenhuma.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod motor;

use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;
use tauri::AppHandle;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const ENGINE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/motor.bin"));
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AsterLink";

#[derive(Serialize)]
struct Info {
    version: &'static str,
    folder: String,
    /// Versão já instalada nessa pasta, se houver.
    installed: Option<String>,
}

fn registered() -> Option<(PathBuf, String)> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL)
        .ok()?;
    let icon: String = key.get_value("DisplayIcon").ok()?;
    let folder = motor::previous_folder(&icon)?;
    let version = key.get_value("DisplayVersion").ok()?;
    folder
        .join("AsterLink.exe")
        .is_file()
        .then_some((folder, version))
}

#[tauri::command]
fn info() -> Info {
    let previous = registered();
    let folder = previous.as_ref().map_or_else(
        || {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("Programs")
                .join("AsterLink")
        },
        |(folder, _)| folder.clone(),
    );
    Info {
        version: env!("CARGO_PKG_VERSION"),
        folder: folder.display().to_string(),
        installed: previous.map(|(_, version)| version),
    }
}

#[tauri::command(async)]
fn choose_folder() -> Option<String> {
    let chosen = rfd::FileDialog::new()
        .set_title("Onde instalar o ASTERLINK")
        .pick_folder()?;
    Some(motor::target_folder(&chosen).display().to_string())
}

#[tauri::command(async)]
fn install(folder: String) -> Result<(), String> {
    let dir = PathBuf::from(&folder);
    if !dir.is_absolute() || folder.contains('"') {
        return Err("Escolha uma pasta válida.".into());
    }
    if motor::app_is_open(&dir) {
        return Err("O ASTERLINK está aberto. Se a janela já está fechada, clique com o direito no ícone perto do relógio e escolha Sair.".into());
    }
    if !motor::can_write(&dir) {
        return Err("Não dá para gravar nessa pasta. Escolha outra.".into());
    }
    // O /D vai por último e sem aspas.
    let code = motor::run(ENGINE, &format!("/S /D={}", dir.display()))
        .map_err(|error| format!("Não deu para instalar: {error}"))?;
    if code != 0 || !dir.join("AsterLink.exe").is_file() {
        return Err(format!("A instalação falhou (código {code})."));
    }
    Ok(())
}

#[tauri::command]
fn open_app(app: AppHandle, folder: String) -> Result<(), String> {
    let dir = PathBuf::from(folder);
    Command::new(dir.join("AsterLink.exe"))
        .current_dir(&dir)
        .spawn()
        .map_err(|error| format!("Não deu para abrir: {error}"))?;
    app.exit(0);
    Ok(())
}

fn main() {
    let line = motor::command_line();
    let tail = motor::tail(&line);
    // Sem o WebView2 não há como desenhar a janela: vai o assistente antigo.
    if motor::is_silent(tail) || tauri::webview_version().is_err() {
        std::process::exit(motor::run(ENGINE, tail).unwrap_or(2));
    }
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            info,
            choose_folder,
            install,
            open_app
        ])
        .run(tauri::generate_context!())
        .expect("não foi possível abrir o instalador");
}
