//! A party no app: criar, chamar, preparar o modpack do convidado, abrir o
//! jogo dele e entrar na sala do anfitrião.

use crate::commands::{launch_game, publish, supported, sync_one};
use crate::state::AppState;
use anyhow::{anyhow, bail, Context, Result};
use modlink_core::catalog::Game;
use modlink_core::net::Node;
use modlink_core::party::{self, Action, Facts, Invite, Party, Step};
use modlink_core::profile::{self, Profile};
use modlink_core::sync::Follow;
use modlink_core::{detect, launch, steamroom};
use serde::Serialize;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager, State};

type Reply<T> = std::result::Result<T, String>;

const EVERY: Duration = Duration::from_secs(2);
/// Depois da marca do menu, o jogo ainda termina de montar a tela.
const MENU_SETTLES: Duration = Duration::from_secs(4);
/// Quanto esperar o modpack do anfitrião aparecer no servidor.
const PACK_WAIT: Duration = Duration::from_secs(30);
/// De quanto em quanto tempo conferir se o anfitrião mudou o modpack.
const PACK_CHECK: Duration = Duration::from_secs(10);

/// O que só este PC sabe sobre a party atual.
#[derive(Default)]
pub struct Run {
    /// De qual party é o resto.
    id: String,
    /// Perfil do convidado que espelha o do anfitrião.
    profile: Option<String>,
    note: Option<String>,
    /// Há uma linha preparando o modpack.
    preparing: bool,
    /// Aceitar mods de fora da Thunderstore.
    trust: bool,
    checked: Option<Instant>,
    /// Última versão do modpack que se tentou copiar.
    tried: Option<String>,
    launched: Option<SystemTime>,
    menu_since: Option<Instant>,
    joined: bool,
    /// Sala do anfitrião, como a Steam informou por último.
    lobby: Option<u64>,
    /// Anfitrião: os mods dele ainda estão sendo conferidos.
    checking: bool,
    /// Por que a conferência não passou; os convidados seguem esperando.
    held: Option<&'static str>,
}

impl Run {
    /// O perfil que o convidado usa nesta party.
    pub fn mirror_name(&self) -> Option<String> {
        self.profile.clone()
    }

    /// Zera quando a party é outra.
    fn follow(&mut self, party: Option<&Party>) -> bool {
        let id = party.map(|p| p.id.as_str()).unwrap_or_default();
        if self.id == id {
            return false;
        }
        *self = Run {
            id: id.to_string(),
            ..Run::default()
        };
        true
    }
}

#[derive(Serialize)]
pub struct InviteView {
    #[serde(flatten)]
    invite: Invite,
    game_name: String,
}

#[derive(Serialize)]
pub struct Screen {
    party: Option<Party>,
    invites: Vec<InviteView>,
    game_name: String,
    /// Perfil que o convidado vai jogar.
    profile: Option<String>,
    note: Option<String>,
    /// A Steam já mostra a sala do anfitrião.
    room: bool,
    /// Neste jogo o pedido de entrada vai sozinho.
    automatic: bool,
    /// No anfitrião: os mods dele ainda estão sendo conferidos.
    checking: bool,
    /// No anfitrião: por que os amigos não foram chamados.
    held: Option<&'static str>,
}

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn game_name(state: &AppState, id: &str) -> String {
    state
        .catalog()
        .ok()
        .and_then(|c| c.game(id).map(|g| g.name.clone()))
        .unwrap_or_else(|| id.to_string())
}

fn appid(state: &AppState, game: &str) -> Option<String> {
    let catalog = state.catalog().ok()?;
    state.detected(&catalog).get(game).map(|a| a.appid.clone())
}

fn changed(handle: &AppHandle) {
    let _ = handle.emit("party-changed", ());
}

#[tauri::command(async)]
pub fn party_screen(state: State<AppState>) -> Screen {
    crate::health::expire(&state);
    let node = state.network.as_ref().ok();
    let party = node.and_then(Node::party);
    let invites = node
        .map(Node::party_invites)
        .unwrap_or_default()
        .into_iter()
        .map(|invite| InviteView {
            game_name: game_name(&state, &invite.game_id),
            invite,
        })
        .collect();
    let automatic = party
        .as_ref()
        .and_then(|p| appid(&state, &p.game_id))
        .is_some_and(|id| party::menu_log(&id).is_some());
    let game_name = party
        .as_ref()
        .map(|p| game_name(&state, &p.game_id))
        .unwrap_or_default();
    let mut run = state.party.lock().unwrap();
    run.follow(party.as_ref());
    Screen {
        party,
        invites,
        game_name,
        profile: run.profile.clone(),
        note: run.note.clone(),
        room: run.lobby.is_some(),
        automatic,
        checking: run.checking,
        held: run.held,
    }
}

/// Cria a party no perfil escolhido e chama os amigos. Devolve quem não deu
/// para chamar, com o motivo.
#[tauri::command(async)]
pub fn party_create(
    state: State<AppState>,
    game: String,
    profile: String,
    friends: Vec<String>,
) -> Reply<Vec<String>> {
    let run = || -> Result<Vec<String>> {
        let catalog = state.catalog()?;
        supported(&catalog, &game)?;
        Profile::open(&state.data, &game, &profile)?;
        let node = state.network()?;
        node.start_party(&game, &profile, steamroom::my_steam_id()?)?;
        if let Some((_, error)) = publish(&state).into_iter().find(|(n, _)| *n == profile) {
            node.leave_party();
            bail!("{error}");
        }
        let failed: Vec<String> = friends
            .iter()
            .filter_map(|friend| {
                let error = node.invite_to_party(friend).err()?;
                Some(format!("{error:#}"))
            })
            .collect();
        // Ninguém recebeu: melhor não deixar uma party vazia.
        if !friends.is_empty() && failed.len() == friends.len() {
            node.leave_party();
            publish(&state);
            bail!("{}", failed[0]);
        }
        Ok(failed)
    };
    run().map_err(text)
}

#[tauri::command(async)]
pub fn party_invite(state: State<AppState>, friend: String) -> Reply<()> {
    let run = || -> Result<()> {
        publish(&state);
        state.network()?.invite_to_party(&friend)
    };
    run().map_err(text)
}

/// Entra na party. O modpack é preparado numa linha própria.
#[tauri::command(async)]
pub fn party_accept(app: AppHandle, state: State<AppState>, party: String, trust: bool) -> Reply<()> {
    let joined = state
        .network()
        .and_then(|node| node.accept_party(&party))
        .map_err(text)?;
    let mut run = state.party.lock().unwrap();
    run.follow(Some(&joined));
    run.trust = trust;
    drop(run);
    prepare_in_background(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn party_decline(state: State<AppState>, party: String) -> Reply<()> {
    state.network().map_err(text)?.decline_party(&party);
    Ok(())
}

#[tauri::command(async)]
pub fn party_code(state: State<AppState>, code: String) -> Reply<()> {
    state.network().map_err(text)?.set_party_code(&code);
    Ok(())
}

#[tauri::command(async)]
pub fn party_leave(app: AppHandle, state: State<AppState>) -> Reply<()> {
    state.network().map_err(text)?.leave_party();
    // Tira do servidor o que a party publicou.
    publish(&state);
    state.party.lock().unwrap().follow(None);
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn party_retry(app: AppHandle) -> Reply<()> {
    prepare_in_background(&app);
    Ok(())
}

/// Botão "Abrir o jogo" do convidado.
#[tauri::command(async)]
pub fn party_open(app: AppHandle, state: State<AppState>) -> Reply<()> {
    let lobby = state.party.lock().unwrap().lobby;
    open_guest(&app, &state, lobby).map_err(text)
}

/// Botão "Entrar na sala" do convidado, com o jogo no menu.
#[tauri::command(async)]
pub fn party_enter(state: State<AppState>) -> Reply<()> {
    let run = || -> Result<()> {
        let party = guest(&state)?;
        let lobby = state.party.lock().unwrap().lobby;
        let lobby = lobby.ok_or_else(|| anyhow!("a sala do anfitrião ainda não apareceu"))?;
        send_join(&state, &party, lobby)
    };
    run().map_err(text)
}

fn guest(state: &AppState) -> Result<Party> {
    let party = state.network()?.party().filter(|p| !p.hosting);
    party.ok_or_else(|| anyhow!("você não está na party de ninguém"))
}

fn send_join(state: &AppState, party: &Party, lobby: u64) -> Result<()> {
    let appid = appid(state, &party.game_id).ok_or_else(|| anyhow!("não achei o jogo"))?;
    let steam = detect::steam_root().context("não achei a Steam")?;
    launch::join(&steam, &party::join_link(&appid, lobby, party.host_steam)?)?;
    state.party.lock().unwrap().joined = true;
    Ok(())
}

/// O anfitrião clicou em Jogar. Com mods a conferir, os convidados esperam
/// o resultado; sem, podem abrir o jogo.
pub fn host_is_playing(state: &AppState, game: &str, profile: &str, modded: bool) {
    let Ok(node) = &state.network else {
        return;
    };
    let Some(party) = node.party().filter(|p| p.hosting && p.game_id == game) else {
        return;
    };
    // Com outro perfil, ou sem os mods, a sala não aceitaria os convidados.
    let has_mods = Profile::open(&state.data, game, profile).is_ok_and(|p| !p.mods.is_empty());
    let checking = state.health.lock().unwrap().pending;
    let mut run = state.party.lock().unwrap();
    run.follow(Some(&party));
    if party.profile != profile || (has_mods && !modded) {
        run.note = Some(format!(
            "a party é no perfil \"{}\" com mods; assim os amigos não são chamados",
            party.profile
        ));
        return;
    }
    run.checking = checking;
    run.held = None;
    run.note = None;
    drop(run);
    node.set_party_started(!checking);
    node.set_party_step(Step::Playing);
}

/// Fim da conferência dos mods do anfitrião. `why`: por que segurar os
/// convidados.
pub fn host_checked(state: &AppState, game: &str, profile: &str, why: Option<&'static str>) {
    let Ok(node) = &state.network else {
        return;
    };
    let ours = |p: &Party| p.hosting && p.game_id == game && p.profile == profile;
    let Some(party) = node.party().filter(ours) else {
        return;
    };
    let mut run = state.party.lock().unwrap();
    run.follow(Some(&party));
    if !run.checking {
        return;
    }
    run.checking = false;
    run.held = why;
    drop(run);
    if why.is_none() {
        node.set_party_started(true);
    }
    changed(&state.handle);
}

/// Botão "Chamar assim mesmo" do anfitrião.
#[tauri::command(async)]
pub fn party_start_anyway(app: AppHandle, state: State<AppState>) -> Reply<()> {
    let node = state.network().map_err(text)?;
    let mut run = state.party.lock().unwrap();
    run.checking = false;
    run.held = None;
    drop(run);
    node.set_party_started(true);
    changed(&app);
    Ok(())
}

fn prepare_in_background(app: &AppHandle) {
    let state = app.state::<AppState>();
    {
        let mut run = state.party.lock().unwrap();
        if run.preparing {
            return;
        }
        run.preparing = true;
        run.note = None;
    }
    let app = app.clone();
    thread::spawn(move || {
        let state = app.state::<AppState>();
        let result = prepare(&app, &state);
        let mut run = state.party.lock().unwrap();
        run.preparing = false;
        run.checked = Some(Instant::now());
        if let Err(error) = result {
            run.note = Some(format!("{error:#}"));
        }
        drop(run);
        let _ = app.emit("progress-end", ());
        changed(&app);
    });
}

/// O perfil que já segue este anfitrião neste modpack, se houver.
fn mirror(state: &AppState, party: &Party) -> Option<(String, Follow)> {
    profile::list(&state.data, &party.game_id)
        .into_iter()
        .filter_map(|name| {
            let opened = Profile::open(&state.data, &party.game_id, &name).ok()?;
            Some((name, Follow::load(&opened)?))
        })
        .filter(|(_, f)| f.owner == party.host)
        .find(|(_, f)| f.slot == party.slot || f.profile == party.profile)
}

/// Deixa o perfil do convidado igual ao do anfitrião.
fn prepare(app: &AppHandle, state: &AppState) -> Result<()> {
    let party = guest(state)?;
    let still_there = || guest(state).is_ok_and(|p| p.id == party.id);
    let node = state.network()?;
    let catalog = state.catalog()?;
    let info: &Game = supported(&catalog, &party.game_id)?;
    if !state.detected(&catalog).contains_key(&party.game_id) {
        node.set_party_step(Step::NoGame);
        bail!("não achei o {} neste PC", info.name);
    }
    let started = Instant::now();
    let pack = loop {
        let found = node
            .remote_packs(&party.host)?
            .into_iter()
            .find(|p| p.slot == party.slot);
        match found {
            Some(pack) => break pack,
            None if started.elapsed() < PACK_WAIT => thread::sleep(Duration::from_millis(500)),
            None => bail!("o modpack do anfitrião não chegou; tente de novo"),
        }
    };
    state.party.lock().unwrap().tried = Some(pack.revision.clone());
    let name = match mirror(state, &party) {
        Some((name, mut follow)) => {
            // Cada vez que o dono religa o compartilhamento, o número muda.
            if follow.slot != party.slot {
                follow.slot = party.slot.clone();
                follow.generation = 0;
                follow.revision.clear();
                let opened = Profile::open(&state.data, &party.game_id, &name)?;
                follow.save(&opened)?;
            }
            name
        }
        None => {
            let trust = state.party.lock().unwrap().trust;
            let _lock = state.writing.lock().unwrap();
            let name = node.follow(&party.host, &party.slot, trust, trust)?;
            if party.temporary {
                // O compartilhamento vai sumir com a party: nada de insistir.
                let opened = Profile::open(&state.data, &party.game_id, &name)?;
                Follow::set_paused(&opened, true)?;
            }
            name
        }
    };
    state.party.lock().unwrap().profile = Some(name.clone());
    changed(app);
    let opened = Profile::open(&state.data, &party.game_id, &name)?;
    let current = Follow::load(&opened).is_some_and(|f| f.revision == pack.revision);
    let mut note = None;
    if !current {
        node.set_party_step(Step::Preparing);
        if let Some(report) = sync_one(state, &party.game_id, &name, true)? {
            if !report.pending.is_empty() {
                bail!("faltam arquivos do anfitrião: {}", report.pending.join(", "));
            }
            if !report.skipped.is_empty() {
                note = Some(format!(
                    "ficaram de fora (vêm do PC do anfitrião): {}",
                    report.skipped.join(", ")
                ));
            }
        }
    }
    if still_there() {
        state.party.lock().unwrap().note = note;
        if guest(state).is_ok_and(|p| p.step != Step::Playing) {
            node.set_party_step(Step::Ready);
        }
    }
    Ok(())
}

/// Abre o jogo do convidado no perfil espelho.
fn open_guest(app: &AppHandle, state: &AppState, lobby: Option<u64>) -> Result<()> {
    let party = guest(state)?;
    let name = state.party.lock().unwrap().profile.clone();
    let name = name.ok_or_else(|| anyhow!("o modpack ainda não está pronto"))?;
    let catalog = state.catalog()?;
    let info = supported(&catalog, &party.game_id)?;
    let opened = Profile::open(&state.data, &party.game_id, &name)?;
    let modded = launch::has_loader(&opened.dir, &info.loader);
    let extra = lobby.map_or_else(Vec::new, |l| vec!["+connect_lobby".into(), l.to_string()]);
    let since = SystemTime::now();
    launch_game(state, &party.game_id, &name, modded, extra)?;
    state.party.lock().unwrap().launched = Some(since);
    state.network()?.set_party_step(Step::Playing);
    changed(app);
    Ok(())
}

fn player_log(file: &str) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(home).join(r"AppData\LocalLow").join(file))
}

/// Uma volta da espera do convidado.
fn watch_guest(app: &AppHandle, state: &AppState, party: &Party, rooms: &mut Option<steamroom::Rooms>) {
    let preparing = {
        let run = state.party.lock().unwrap();
        run.preparing || run.checked.is_some_and(|c| c.elapsed() < PACK_CHECK)
    };
    if !preparing && matches!(party.step, Step::Ready | Step::Playing | Step::Preparing) {
        // O anfitrião pode ter mudado um mod no meio da party.
        let current = mirror(state, party).map(|(_, f)| f.revision);
        let remote = state
            .network()
            .and_then(|n| n.remote_packs(&party.host))
            .ok()
            .and_then(|packs| packs.into_iter().find(|p| p.slot == party.slot));
        state.party.lock().unwrap().checked = Some(Instant::now());
        let tried = state.party.lock().unwrap().tried.clone();
        let outdated = remote.is_some_and(|p| {
            party::needs_copy(current.as_deref(), &p.revision, tried.as_deref())
        });
        // Com o jogo aberto não dá para mexer no perfil.
        if outdated && party.step != Step::Playing {
            prepare_in_background(app);
            return;
        }
    }
    let ready = matches!(party.step, Step::Ready | Step::Playing);
    if !party.started || !ready {
        return;
    }
    let Some(appid) = appid(state, &party.game_id) else {
        return;
    };
    if rooms.is_none() {
        match steamroom::Rooms::open() {
            Ok(open) => *rooms = Some(open),
            Err(error) => {
                let note = format!("a Steam não informa a sala ({error:#}); use o código");
                state.party.lock().unwrap().note = Some(note);
            }
        }
    }
    let lobby = rooms
        .as_ref()
        .and_then(|r| r.room_of(party.host_steam, &appid));
    let menu = party::menu_log(&appid);
    let running = state
        .catalog()
        .ok()
        .and_then(|c| c.game(&party.game_id).map(|g| detect::running(&g.exe_names)))
        .unwrap_or(false);
    // A entrada espera a conferência dos mods do jogo que abrimos daqui.
    let (mods_pending, mods_broken) = {
        let health = state.health.lock().unwrap();
        let broken = health.report.as_ref().map_or(0, |r| r.failed.len());
        (health.pending, broken)
    };
    let mut run = state.party.lock().unwrap();
    let appeared = run.lobby.is_some() != lobby.is_some();
    run.lobby = lobby;
    let at_menu = menu.as_ref().is_some_and(|known| {
        let Some(launched) = run.launched else {
            // Aberto por fora: a pessoa já está jogando.
            return running;
        };
        let marked = player_log(known.file)
            .is_some_and(|log| party::reached_menu(&log, known.marker, launched));
        if !marked {
            return false;
        }
        run.menu_since.get_or_insert_with(Instant::now).elapsed() >= MENU_SETTLES
    });
    let action = party::next(&Facts {
        started: party.started,
        ready,
        menu_game: menu.is_some(),
        running,
        launched: run.launched.is_some(),
        at_menu,
        lobby,
        joined: run.joined,
        mods_pending: run.launched.is_some() && mods_pending,
        mods_broken: run.launched.is_some() && mods_broken > 0,
    });
    // Com mod que não carregou, a entrada fica por conta da pessoa.
    let mut warned = false;
    if run.launched.is_some() && !run.joined && lobby.is_some() && mods_broken > 0 {
        let note = "algum mod não carregou; a entrada automática parou. Use Entrar na sala se quiser assim mesmo";
        warned = run.note.as_deref() != Some(note);
        run.note = Some(note.into());
    }
    drop(run);
    let result = match action {
        Action::Wait => Ok(()),
        Action::Launch => open_guest(app, state, None),
        Action::LaunchInto(lobby) => {
            let opened = open_guest(app, state, Some(lobby));
            state.party.lock().unwrap().joined = opened.is_ok();
            opened
        }
        Action::Join(lobby) => send_join(state, party, lobby),
    };
    if let Err(error) = result {
        let mut run = state.party.lock().unwrap();
        run.note = Some(format!("{error:#}"));
        // Sem insistir sozinho: ficam os botões.
        run.launched.get_or_insert_with(SystemTime::now);
        run.joined = true;
    }
    if appeared || warned || action != Action::Wait {
        changed(app);
    }
}

pub fn start(handle: AppHandle) {
    thread::spawn(move || {
        let mut rooms = None;
        loop {
            thread::sleep(EVERY);
            let state = handle.state::<AppState>();
            let Ok(node) = &state.network else {
                continue;
            };
            let party = node.party();
            if state.party.lock().unwrap().follow(party.as_ref()) {
                changed(&handle);
            }
            match party {
                Some(party) if !party.hosting => watch_guest(&handle, &state, &party, &mut rooms),
                _ => rooms = None,
            }
        }
    });
}
