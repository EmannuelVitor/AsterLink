//! O que o app faz no Windows com a janela fechada: ícone da bandeja e avisos.

use crate::state::AppState;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Window, WindowEvent};
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

/// Como o Windows conhece o app nos avisos.
const APP_ID: &str = "br.asterlink.app";
const TRAY: &str = "asterlink";
/// O clique num aviso só chega enquanto o objeto dele existir.
static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

/// Se a página deve estar desenhando.
static PAGE: AtomicBool = AtomicBool::new(true);
static APPLYING: Mutex<()> = Mutex::new(());

/// Esconder a janela não avisa a página, e ela continua animando para ninguém.
fn page_visible(app: &AppHandle, visible: bool) {
    if PAGE.swap(visible, Ordering::SeqCst) == visible {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        // Vale o pedido mais novo, seja qual for a ordem em que as tarefas rodem.
        let _one = APPLYING.lock().unwrap();
        let page: &tauri::Webview = window.as_ref();
        let _ = if PAGE.load(Ordering::SeqCst) {
            page.show()
        } else {
            page.hide()
        };
    });
}

/// Traz a janela de volta, de onde ela estiver.
pub fn open_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        page_visible(app, true);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("tray", false);
    }
}

pub fn start(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Abrir o ASTERLINK", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("ASTERLINK")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => open_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    let state = app.state::<AppState>();
    show_tray(app, state.settings.lock().unwrap().tray);
    // Sem isso o Windows não sabe de quem é o aviso e não mostra nada.
    let _ = register(&state.data);
    Ok(())
}

pub fn show_tray(app: &AppHandle, visible: bool) {
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_visible(visible);
    }
}

/// Fechar a janela guarda o app perto do relógio, se a pessoa quiser assim.
pub fn window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    if window.label() == "main" {
        match event {
            // Minimizada, a janela fica com tamanho zero.
            WindowEvent::Resized(size) => {
                let shown = window.is_visible().unwrap_or(true);
                page_visible(app, shown && size.width > 0 && size.height > 0);
            }
            // Ao ir para a bandeja, o Windows ainda manda foco à janela escondida.
            WindowEvent::Focused(true) if window.is_visible().unwrap_or(true) => {
                page_visible(app, true);
            }
            _ => {}
        }
    }
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let state = app.state::<AppState>();
    let (keep, told) = {
        let settings = state.settings.lock().unwrap();
        (settings.tray, settings.tray_told)
    };
    if window.label() != "main" || !keep {
        return;
    }
    api.prevent_close();
    let _ = window.hide();
    page_visible(app, false);
    let _ = window.emit("tray", true);
    // Na primeira vez, contar para onde a janela foi.
    if !told {
        state.settings.lock().unwrap().tray_told = true;
        let _ = state.save_settings();
        let _ = toast(
            app,
            "O ASTERLINK continua aberto",
            "Ele fica perto do relógio. Para fechar de vez, clique com o direito no ícone e escolha Sair.",
        );
    }
}

fn register(data: &Path) -> std::io::Result<()> {
    let classes = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (key, _) = classes.create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_value("DisplayName", &"ASTERLINK")?;
    let icon = data.join("icone.png");
    fs::write(&icon, include_bytes!("../icons/icon.png"))?;
    key.set_value("IconUri", &icon.as_os_str())
}

fn markup(title: &str, body: &str) -> String {
    // O nome e a mensagem vêm de outra pessoa: entram como texto, nunca como XML.
    let text = |value: &str, max: usize| {
        let mut safe = String::new();
        for c in value.chars().filter(|c| !c.is_control()).take(max) {
            match c {
                '&' => safe.push_str("&amp;"),
                '<' => safe.push_str("&lt;"),
                '>' => safe.push_str("&gt;"),
                '"' => safe.push_str("&quot;"),
                '\'' => safe.push_str("&apos;"),
                // Os dois que o XML não aceita de jeito nenhum.
                '\u{fffe}' | '\u{ffff}' => {}
                _ => safe.push(c),
            }
        }
        safe
    };
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        text(title, 80),
        text(body, 200)
    )
}

/// Um aviso do Windows. Clicar nele abre a janela.
pub fn toast(app: &AppHandle, title: &str, body: &str) -> windows::core::Result<()> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(markup(title, body)))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    let app = app.clone();
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        open_window(&app);
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    let mut shown = SHOWN.lock().unwrap();
    shown.push(toast);
    let extra = shown.len().saturating_sub(8);
    shown.drain(..extra);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_e_mensagem_de_outra_pessoa_nao_viram_xml() {
        let xml = markup("Ana <b> & \"cia\"", "oi</text><audio src='x'/>\u{0}\u{ffff}");
        assert!(xml.contains("<text>Ana &lt;b&gt; &amp; &quot;cia&quot;</text>"));
        assert!(xml.contains("<text>oi&lt;/text&gt;&lt;audio src=&apos;x&apos;/&gt;</text>"));
        assert!(markup("t", &"z".repeat(500)).matches('z').count() == 200, "mensagem comprida é cortada");
    }
}
