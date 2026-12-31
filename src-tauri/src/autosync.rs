//! Mantém os perfis seguidos iguais aos dos amigos, sem ninguém precisar pedir.

use crate::commands::{apply_change, publish, sync_one};
use crate::state::AppState;
use modlink_core::net::{Node, Status};
use modlink_core::profile::{self, Profile};
use modlink_core::sync::Follow;
use std::fs;
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const EVERY: Duration = Duration::from_secs(15);
/// Perfis são leves e não esperam a sincronização dos modpacks.
const CARDS_EVERY: Duration = Duration::from_secs(3);

pub fn start(handle: AppHandle) {
    let cards = handle.clone();
    thread::spawn(move || loop {
        thread::sleep(CARDS_EVERY);
        if let Ok(node) = &cards.state::<AppState>().network {
            node.fetch_cards();
        }
    });
    thread::spawn(move || loop {
        thread::sleep(EVERY);
        check(&handle);
    });
}

fn check(handle: &AppHandle) {
    let state = handle.state::<AppState>();
    crate::health::expire(&state);
    let Ok(node) = &state.network else {
        return;
    };
    // Sem servidor não há o que conferir, e a tela já avisa.
    if node.status() != Status::Online {
        return;
    }
    // Antes de publicar, para o que os convidados pediram já sair junto.
    serve(handle, &state, node);
    for (name, message) in publish(&state) {
        report_error(handle, &state, format!("publicar/{name}"), &name, message);
    }
    let Ok(games) = fs::read_dir(state.data.join("games")) else {
        return;
    };
    for game in games.flatten().filter_map(|e| e.file_name().into_string().ok()) {
        for name in profile::list(&state.data, &game) {
            invited(handle, &state, node, &game, &name);
            let follow = Profile::open(&state.data, &game, &name)
                .ok()
                .and_then(|p| Follow::load(&p));
            // Quem não segue ninguém, ou desligou a automática, fica como está.
            if follow.is_none_or(|f| f.paused) {
                continue;
            }
            let key = format!("{game}/{name}");
            match sync_one(&state, &game, &name, false) {
                Ok(report) => {
                    state.sync_errors.lock().unwrap().remove(&key);
                    if let Some(report) = report.filter(|r| !r.is_empty()) {
                        let _ = handle.emit("synced", (&game, &name, report));
                    }
                }
                Err(error) => {
                    report_error(handle, &state, key, &name, format!("{error:#}"));
                }
            }
            // A barra de progresso é escondida pela tela.
            let _ = handle.emit("progress-end", ());
        }
    }
}

/// Pedidos dos convidados de um modpack comunitário.
fn serve(handle: &AppHandle, state: &AppState, node: &Node) {
    for asked in node.changes() {
        let key = format!("pedido/{}", asked.change.id);
        match apply_change(state, &asked) {
            Ok(Some(applied)) => {
                state.sync_errors.lock().unwrap().remove(&key);
                let _ = handle.emit("community", (&asked.name, &asked.profile, applied));
                let _ = handle.emit("progress-end", ());
            }
            // O jogo está aberto.
            Ok(None) => {}
            Err(error) => {
                let message = format!("pedido de {}: {error:#}", asked.name);
                report_error(handle, state, key, &asked.profile, message);
            }
        }
    }
}

/// Convite chegando ou saindo, mesmo sem o modpack mudar.
fn invited(handle: &AppHandle, state: &AppState, node: &Node, game: &str, name: &str) {
    let _lock = state.writing.lock().unwrap();
    let waiting = || {
        let follow = Profile::open(&state.data, game, name).ok().and_then(|p| Follow::load(&p));
        follow.map_or(0, |f| f.pending.len())
    };
    let before = waiting();
    if let Ok(Some(open)) = node.refresh_follow(game, name) {
        let _ = handle.emit("invited", (name, open));
    } else if waiting() < before {
        // O dono respondeu: a tela deixa de mostrar "esperando".
        let _ = handle.emit("answered", name);
    }
}

/// Avisa uma vez, não a cada tentativa.
fn report_error(handle: &AppHandle, state: &AppState, key: String, name: &str, message: String) {
    let previous = state
        .sync_errors
        .lock()
        .unwrap()
        .insert(key, message.clone());
    if previous.as_ref() != Some(&message) {
        let _ = handle.emit("sync-failed", (name, message));
    }
}
