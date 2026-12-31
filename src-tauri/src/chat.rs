//! O chat na tela: abrir a conversa, mandar e buscar GIF.

use crate::state::AppState;
use modlink_core::chat::{Content, Message, Suggested};
use modlink_core::klipy;
use serde::Serialize;
use tauri::State;

type Reply<T> = std::result::Result<T, String>;

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[derive(Serialize)]
pub struct Conversation {
    messages: Vec<Message>,
    /// O servidor está no ar e sabe guardar mensagens.
    ready: bool,
    /// O dono do servidor configurou a chave do Klipy.
    gifs: bool,
}

/// Abrir a conversa marca tudo como visto.
#[tauri::command(async)]
pub fn chat_open(state: State<AppState>, friend: String) -> Reply<Conversation> {
    let node = state.network().map_err(text)?;
    node.mark_read(&friend).map_err(text)?;
    Ok(Conversation {
        messages: node.conversation(&friend),
        ready: node.chat_ready(),
        gifs: node.klipy_key().is_some(),
    })
}

#[tauri::command(async)]
pub fn chat_send(state: State<AppState>, friend: String, content: Content) -> Reply<()> {
    let node = state.network().map_err(text)?;
    node.send_message(&friend, content).map_err(text)?;
    Ok(())
}

/// Para a tela de busca: o que os amigos sugeriram deste jogo.
#[tauri::command(async)]
pub fn suggestions(state: State<AppState>, game: String) -> Reply<Vec<Suggested>> {
    Ok(state.network().map_err(text)?.suggestions(&game))
}

#[tauri::command(async)]
pub fn chat_clear(state: State<AppState>, friend: String) -> Reply<()> {
    state.network().map_err(text)?.clear_chat(&friend).map_err(text)
}

#[tauri::command(async)]
pub fn gif_search(state: State<AppState>, query: String, page: u32) -> Reply<klipy::Page> {
    state.network().map_err(text)?.gifs(&query, page).map_err(text)
}
