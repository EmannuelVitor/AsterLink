//! Depois de abrir o jogo com mods, confere no registro do BepInEx quem não
//! carregou, quem deu erro e quem fica repetindo erro, e conta à party.

use crate::state::AppState;
use modlink_core::detect;
use modlink_core::modlog::{self, ModReport, Repeats};
use modlink_core::party::hold_reason;
use modlink_core::profile::Profile;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{Emitter, Manager};

const EVERY: Duration = Duration::from_secs(3);
/// Depois de carregar, os mods ainda se acertam: espera antes do veredito.
const SETTLE: Duration = Duration::from_secs(8);
/// Quanto esperar o jogo abrir e o carregador terminar.
const GIVE_UP: Duration = Duration::from_secs(3 * 60);
/// Depois do veredito, o registro inteiro só é relido de vez em quando: ele
/// cresce, e o jogo está rodando. O que entra de novo é lido a cada volta.
const REREAD: Duration = Duration::from_secs(30);

/// A conferência da última vez que o jogo foi aberto daqui.
#[derive(Default)]
pub struct Health {
    /// Cada abertura é uma conferência nova; a anterior para sozinha.
    round: u64,
    /// Ainda sem veredito.
    pub pending: bool,
    pub report: Option<ModReport>,
    /// Os mods conferidos: o `mods.json` e o que havia nele.
    checked: Option<(PathBuf, Vec<u8>)>,
}

#[derive(Clone, Serialize)]
struct Checked {
    profile: String,
    #[serde(flatten)]
    report: ModReport,
}

/// Uma abertura sem o que conferir: esquece a anterior.
pub fn forget(state: &AppState) {
    let mut health = state.health.lock().unwrap();
    health.round += 1;
    health.pending = false;
    health.report = None;
    health.checked = None;
    drop(health);
    clear_screens(state);
}

/// Mods postos, tirados ou desligados depois da conferência: o aviso já não vale
/// e sai sozinho.
pub fn expire(state: &AppState) {
    let stale = {
        let health = state.health.lock().unwrap();
        let checked = health.checked.as_ref().filter(|_| !health.pending);
        checked.is_some_and(|(file, before)| fs::read(file).ok().as_ref() != Some(before))
    };
    if stale {
        forget(state);
    }
}

fn clear_screens(state: &AppState) {
    if let Ok(node) = &state.network {
        node.clear_party_mods();
    }
}

pub struct Launched {
    pub game: String,
    pub profile: String,
    pub profile_dir: PathBuf,
    pub exe_names: Vec<String>,
    /// Antes de o jogo abrir.
    pub since: SystemTime,
}

pub fn watch(state: &AppState, launched: Launched) {
    forget(state);
    let round = {
        let mut health = state.health.lock().unwrap();
        health.pending = true;
        let file = launched.profile_dir.join("mods.json");
        health.checked = fs::read(&file).ok().map(|bytes| (file, bytes));
        health.round
    };
    let handle = state.handle.clone();
    thread::spawn(move || {
        let state = handle.state::<AppState>();
        let log = modlog::path(&launched.profile_dir);
        let started = Instant::now();
        let mut loaded_at = None;
        let mut seen_running = false;
        // O que a tela já avisou: os nomes, sem a contagem, que muda sempre.
        let mut told = Vec::new();
        let mut reading = None;
        let mut read_at = Instant::now();
        let mut repeats = Repeats::default();
        let mods: Vec<String> = Profile::open(&state.data, &launched.game, &launched.profile)
            .map(|p| p.mods.into_iter().map(|m| m.full_name).collect())
            .unwrap_or_default();
        // A party só ouve o primeiro veredito.
        let mut decided = false;
        loop {
            thread::sleep(EVERY);
            let running = detect::running(&launched.exe_names);
            seen_running |= running;
            let closed = seen_running && !running;
            if !decided || closed || read_at.elapsed() >= REREAD {
                reading = modlog::read_since(&log, launched.since);
                read_at = Instant::now();
            }
            repeats.follow(&log, launched.since);
            if reading.as_ref().is_some_and(|r| r.complete) {
                loaded_at.get_or_insert_with(Instant::now);
            }
            let due = loaded_at.is_some_and(|at: Instant| at.elapsed() >= SETTLE)
                || started.elapsed() >= GIVE_UP
                || closed;
            if due {
                let complete = loaded_at.is_some();
                let report = reading.as_ref().map(|r| {
                    let mut report = r.report.clone();
                    report.repeating = repeats
                        .names()
                        .iter()
                        .map(|plugin| modlog::package(plugin, &mods))
                        .collect();
                    report
                });
                {
                    let mut health = state.health.lock().unwrap();
                    if health.round != round {
                        return;
                    }
                    health.pending = false;
                    health.report = report.clone();
                }
                if !decided {
                    decided = true;
                    let why = hold_reason(running, complete, report.as_ref());
                    crate::party::host_checked(&state, &launched.game, &launched.profile, why);
                }
                // Sem registro não dá para afirmar nada.
                if let Some(report) = report {
                    share(&state, &launched, &report);
                    let names = names(&report);
                    if names != told {
                        let checked = Checked {
                            profile: launched.profile.clone(),
                            report: report.clone(),
                        };
                        let _ = handle.emit("mods-checked", checked);
                        told = names;
                    }
                }
            } else if state.health.lock().unwrap().round != round {
                return;
            }
            if closed || (!seen_running && started.elapsed() >= GIVE_UP) {
                break;
            }
        }
        let mut health = state.health.lock().unwrap();
        if health.round == round {
            health.pending = false;
        }
    });
}

/// Quem está em cada lista, sem o "(12 erros)".
fn names(report: &ModReport) -> Vec<String> {
    let lists = [&report.failed, &report.errored, &report.repeating];
    lists
        .iter()
        .enumerate()
        .flat_map(|(list, names)| {
            names.iter().map(move |name| {
                let name = name.split(" (").next().unwrap_or(name);
                format!("{list} {name}")
            })
        })
        .collect()
}

/// Na party deste jogo, o anfitrião fica sabendo.
fn share(state: &AppState, launched: &Launched, report: &ModReport) {
    let Ok(node) = &state.network else {
        return;
    };
    let Some(party) = node.party().filter(|p| p.game_id == launched.game) else {
        return;
    };
    let profile = if party.hosting {
        Some(party.profile)
    } else {
        state.party.lock().unwrap().mirror_name()
    };
    if profile.as_deref() == Some(launched.profile.as_str()) {
        node.set_party_mods(report.clone());
    }
}
