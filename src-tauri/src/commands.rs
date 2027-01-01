//! Comandos chamados pela tela. Todos rodam fora da thread da janela.

use crate::desktop;
use crate::health;
use crate::state::AppState;
use anyhow::{anyhow, bail, Context};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use crate::activity::Playing;
use modlink_core::net::Activity;
use modlink_core::catalog::{Catalog, Game, Loader};
use modlink_core::manager::{self, Outcome, Recipe};
use modlink_core::card::Card;
use modlink_core::net::{FriendRequest, FriendView, PackInfo, Probe, Status, MAX_FRIENDS, MAX_PARTY};
use modlink_core::pack::{Pack, PackMod};
use modlink_core::profile::{self, broken_dependencies, Broken, InstalledMod, Profile};
use modlink_core::store::{version_key, Page, Query, Want};
use modlink_core::sync::{Follow, Report};
use modlink_core::community::{self, Applied, Incoming, Setting, Toggle};
use modlink_core::{code, config, detect, launch, update};
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::SystemTime;
use tauri::{AppHandle, Manager, State};

type Reply<T> = Result<T, String>;

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

pub fn supported<'a>(catalog: &'a Catalog, id: &str) -> anyhow::Result<&'a Game> {
    let game = catalog
        .game(id)
        .ok_or_else(|| anyhow!("jogo desconhecido"))?;
    if !game.loader.supported() {
        bail!("o carregador {} ainda não é suportado", game.loader.label());
    }
    Ok(game)
}

fn open_profile(state: &AppState, game: &str, name: &str) -> anyhow::Result<(Arc<Catalog>, Profile)> {
    let catalog = state.catalog()?;
    supported(&catalog, game)?;
    let profile = Profile::open(&state.data, game, name)?;
    Ok((catalog, profile))
}

#[derive(Serialize)]
pub struct AppInfo {
    /// Versão do app, a mesma do instalador.
    version: String,
    player_name: String,
    visible: bool,
    server_url: String,
    network_error: Option<String>,
    steam_found: bool,
    tray: bool,
    notify: bool,
    max_friends: usize,
    max_party: usize,
}

#[tauri::command(async)]
pub fn get_state(app: AppHandle, state: State<AppState>) -> AppInfo {
    let settings = state.settings.lock().unwrap().clone();
    AppInfo {
        version: app.package_info().version.to_string(),
        player_name: settings.player_name,
        visible: settings.visible,
        server_url: settings.server_url,
        network_error: state.network.as_ref().err().cloned(),
        steam_found: detect::steam_root().is_some(),
        tray: settings.tray,
        notify: settings.notify,
        max_friends: MAX_FRIENDS,
        max_party: MAX_PARTY,
    }
}

#[tauri::command(async)]
pub fn set_preferences(app: AppHandle, state: State<AppState>, tray: bool, notify: bool) -> Reply<()> {
    {
        let mut settings = state.settings.lock().unwrap();
        settings.tray = tray;
        settings.notify = notify;
    }
    desktop::show_tray(&app, tray);
    state.save_settings().map_err(text)
}

/// Aviso do Windows. Com a janela na frente, o aviso de dentro do app basta.
#[tauri::command(async)]
pub fn notify(app: AppHandle, state: State<AppState>, title: String, body: String) -> Reply<()> {
    if !state.settings.lock().unwrap().notify {
        return Ok(());
    }
    let focused = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_focused().unwrap_or(false));
    if focused {
        return Ok(());
    }
    desktop::toast(&app, &title, &body).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn save_settings(
    state: State<AppState>,
    player_name: String,
    visible: bool,
    server_url: String,
) -> Reply<()> {
    let name: String = player_name.trim().chars().take(40).collect();
    if name.is_empty() {
        return Err("escolha um nome".into());
    }
    let server = server_url.trim().to_string();
    if server.len() > 200 {
        return Err("endereço grande demais".into());
    }
    if let Ok(network) = &state.network {
        // Primeiro o endereço: se for inválido, nada é salvo.
        if state.settings.lock().unwrap().server_url != server {
            network.set_server(&server).map_err(text)?;
        }
        network.set_name(&name);
        network.set_visible(visible);
    }
    {
        let mut settings = state.settings.lock().unwrap();
        settings.player_name = name;
        settings.visible = visible;
        settings.server_url = server;
    }
    state.save_settings().map_err(text)
}

/// Volta a conectar quando a mesma identidade tinha aberto em outro PC.
#[tauri::command(async)]
pub fn reconnect(state: State<AppState>) -> Reply<()> {
    let server = state.settings.lock().unwrap().server_url.clone();
    state.network().map_err(text)?.set_server(&server).map_err(text)
}

#[derive(Serialize)]
pub struct GameView {
    id: String,
    name: String,
    cover: String,
    loader: String,
    supported: bool,
    installed: bool,
    dir: Option<String>,
    server: bool,
    search: String,
}

#[tauri::command(async)]
pub fn list_games(state: State<AppState>) -> Reply<Vec<GameView>> {
    let catalog = state.catalog().map_err(text)?;
    let found = state.detected(&catalog);
    Ok(catalog
        .games
        .iter()
        .map(|g| GameView {
            id: g.id.clone(),
            name: g.name.clone(),
            cover: g.cover.clone(),
            loader: g.loader.label().to_string(),
            supported: g.loader.supported(),
            installed: found.contains_key(&g.id),
            dir: found.get(&g.id).map(|a| a.dir.display().to_string()),
            server: g.server,
            search: format!("{} {}", g.name, g.search_terms.join(" ")).to_lowercase(),
        })
        .collect())
}

#[derive(Serialize, Default)]
pub struct ArtView {
    hero: Option<String>,
    logo: Option<String>,
}

fn data_url(path: Option<std::path::PathBuf>, mime: &str) -> Option<String> {
    let path = path?;
    if std::fs::metadata(&path).ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", BASE64.encode(bytes)))
}

/// Fundo e logotipo do jogo, lidos do cache da Steam neste PC.
#[tauri::command(async)]
pub fn game_art(state: State<AppState>, game: String) -> Reply<ArtView> {
    let catalog = state.catalog().map_err(text)?;
    let (Some(root), Some(info)) = (detect::steam_root(), catalog.game(&game)) else {
        return Ok(ArtView::default());
    };
    for appid in &info.steam_ids {
        let art = detect::art(&root, appid);
        if art.hero.is_some() || art.logo.is_some() {
            return Ok(ArtView {
                hero: data_url(art.hero, "image/jpeg"),
                logo: data_url(art.logo, "image/png"),
            });
        }
    }
    Ok(ArtView::default())
}

#[tauri::command(async)]
pub fn set_game_dir(state: State<AppState>, game: String) -> Reply<bool> {
    let catalog = state.catalog().map_err(text)?;
    let game = supported(&catalog, &game).map_err(text)?;
    let Some(dir) = rfd::FileDialog::new()
        .set_title(format!("Pasta do {}", game.name))
        .pick_folder()
    else {
        return Ok(false);
    };
    if !game.exe_names.iter().any(|exe| dir.join(exe).is_file()) {
        return Err(format!(
            "essa pasta não tem o executável do jogo ({})",
            game.exe_names.join(", ")
        ));
    }
    state
        .settings
        .lock()
        .unwrap()
        .game_dirs
        .insert(game.id.clone(), dir);
    state.save_settings().map_err(text)?;
    Ok(true)
}

#[tauri::command(async)]
pub fn profiles(state: State<AppState>, game: String) -> Reply<Vec<String>> {
    let catalog = state.catalog().map_err(text)?;
    supported(&catalog, &game).map_err(text)?;
    let mut names = profile::list(&state.data, &game);
    if names.is_empty() {
        let _lock = state.writing.lock().unwrap();
        names.push(Profile::create_unique(&state.data, &game, "Padrão").map_err(text)?.name);
    }
    Ok(names)
}

#[tauri::command(async)]
pub fn create_profile(state: State<AppState>, game: String, name: String) -> Reply<String> {
    let catalog = state.catalog().map_err(text)?;
    supported(&catalog, &game).map_err(text)?;
    let _lock = state.writing.lock().unwrap();
    Ok(Profile::create(&state.data, &game, &name).map_err(text)?.name)
}

#[tauri::command(async)]
pub fn delete_profile(state: State<AppState>, game: String, name: String) -> Reply<()> {
    let catalog = state.catalog().map_err(text)?;
    supported(&catalog, &game).map_err(text)?;
    ensure_free(&state, &catalog, &game, &name, "apagar").map_err(text)?;
    let _lock = state.writing.lock().unwrap();
    if let Ok(network) = &state.network {
        network.set_shared(&game, &name, false).map_err(text)?;
    }
    Profile::delete(&state.data, &game, &name).map_err(text)
}

/// Não dá para renomear nem apagar a pasta que o jogo ou uma party está usando.
fn ensure_free(state: &AppState, catalog: &Catalog, game: &str, name: &str, action: &str) -> anyhow::Result<()> {
    if detect::running(&supported(catalog, game)?.exe_names) {
        bail!("feche o jogo antes de {action}");
    }
    let mirrored = state.party.lock().unwrap().mirror_name();
    let party = state.network.as_ref().ok().and_then(|n| n.party());
    let in_party = party.is_some_and(|p| {
        let used = if p.hosting { Some(p.profile) } else { mirrored };
        p.game_id == game && used.as_deref() == Some(name)
    });
    if in_party {
        bail!("este modpack está numa party; saia dela antes de {action}");
    }
    Ok(())
}

#[tauri::command(async)]
pub fn rename_profile(state: State<AppState>, game: String, name: String, to: String) -> Reply<String> {
    let catalog = state.catalog().map_err(text)?;
    ensure_free(&state, &catalog, &game, &name, "renomear").map_err(text)?;
    let network = state.network.as_ref().ok();
    let renamed = {
        let _lock = state.writing.lock().unwrap();
        let renamed = Profile::rename(&state.data, &game, &name, &to).map_err(text)?;
        if let Some(network) = network {
            network.rename_shared(&game, &name, &renamed).map_err(text)?;
        }
        renamed
    };
    // Os amigos passam a ver o nome novo; se falhar, a sincronização repete.
    publish(&state);
    Ok(renamed)
}

/// Um modpack deste PC, para a aba "Modpacks".
#[derive(Serialize)]
pub struct Modpack {
    game: String,
    profile: String,
    mods: usize,
    /// Nome e ícone dos primeiros mods, para reconhecer de relance.
    first: Vec<(String, String)>,
    /// De quem é o modpack que este acompanha.
    follows: Option<String>,
    /// Pode receber mods: é meu, ou é comunitário e fui convidado.
    open: bool,
    shared: bool,
    /// Fui convidado a mexer nele, ou convidei alguém para o meu.
    community: bool,
    /// Quem convidei para o meu.
    members: Vec<String>,
}

#[tauri::command(async)]
pub fn modpacks(state: State<AppState>) -> Reply<Vec<Modpack>> {
    let catalog = state.catalog().map_err(text)?;
    let mut found = Vec::new();
    let games = std::fs::read_dir(state.data.join("games")).into_iter().flatten().flatten();
    for game in games.map(|e| e.file_name().to_string_lossy().into_owned()) {
        if catalog.game(&game).is_none() {
            continue;
        }
        for name in profile::list(&state.data, &game) {
            let Ok(profile) = Profile::open(&state.data, &game, &name) else {
                continue;
            };
            let follow = Follow::load(&profile);
            let open = follow.as_ref().is_none_or(|f| f.community);
            let invited = follow.as_ref().is_some_and(|f| f.community);
            let members: Vec<String> = match &state.network {
                Ok(node) if follow.is_none() => {
                    let ids = node.members(&game, &name);
                    let friends = node.friends().into_iter();
                    friends.filter(|f| ids.contains(&f.id)).map(|f| f.name).collect()
                }
                _ => Vec::new(),
            };
            let follows = follow.map(|f| f.owner_name);
            // O "Padrão" vazio é criado sozinho ao abrir o jogo: não é modpack.
            if profile.mods.is_empty() && follows.is_none() && name == "Padrão" {
                continue;
            }
            found.push(Modpack {
                game: game.clone(),
                mods: profile.mods.len(),
                first: profile.mods.iter().take(8).map(|m| (m.full_name.clone(), m.icon.clone())).collect(),
                follows,
                open,
                shared: state.network.as_ref().is_ok_and(|n| n.is_shared(&game, &name)),
                community: invited || !members.is_empty(),
                members,
                profile: name,
            });
        }
    }
    Ok(found)
}

/// Um modpack comunitário para o qual fui convidado e ainda não sigo.
#[derive(Serialize)]
pub struct Invite {
    friend: String,
    name: String,
    slot: String,
    game: String,
    profile: String,
    mods: usize,
}

#[tauri::command(async)]
pub fn community_invites(state: State<AppState>) -> Reply<Vec<Invite>> {
    let Ok(node) = &state.network else {
        return Ok(Vec::new());
    };
    let catalog = state.catalog().map_err(text)?;
    let mut found = Vec::new();
    for friend in node.friends() {
        // Sem servidor não há o que listar.
        let Ok(packs) = node.remote_packs(&friend.id) else {
            continue;
        };
        for pack in packs {
            if !pack.community || catalog.game(&pack.game_id).is_none() {
                continue;
            }
            let followed = profile::list(&state.data, &pack.game_id).iter().any(|name| {
                Profile::open(&state.data, &pack.game_id, name)
                    .ok()
                    .and_then(|p| Follow::load(&p))
                    .is_some_and(|f| f.owner == friend.id && f.slot == pack.slot)
            });
            if !followed {
                found.push(Invite {
                    friend: friend.id.clone(),
                    name: friend.name.clone(),
                    slot: pack.slot,
                    game: pack.game_id,
                    profile: pack.profile,
                    mods: pack.mods,
                });
            }
        }
    }
    Ok(found)
}

/// Um perfil que segue um amigo só muda pela sincronização.
fn ensure_editable(profile: &Profile) -> anyhow::Result<()> {
    if let Some(follow) = Follow::load(profile) {
        bail!(
            "este perfil segue o modpack de {}; pare de seguir para mexer nele",
            follow.owner_name
        );
    }
    Ok(())
}

/// Pôr, tirar e trocar a versão de mods: num modpack comunitário o convidado
/// também pode.
fn ensure_mods_editable(profile: &Profile) -> anyhow::Result<()> {
    if Follow::load(profile).is_some_and(|f| f.community) {
        return Ok(());
    }
    ensure_editable(profile)
}

/// O que mudou num perfil comunitário vira pedido para o dono. Nos outros
/// perfis não faz nada.
fn tell_owner(state: &AppState, game: &str, profile: &str, before: &[InstalledMod]) -> anyhow::Result<()> {
    let now = Profile::open(&state.data, game, profile)?;
    if !Follow::load(&now).is_some_and(|f| f.community) {
        return Ok(());
    }
    let add = community::added(before, &now.mods);
    let remove = before
        .iter()
        .filter(|old| now.find(&old.full_name).is_none())
        .map(|old| old.full_name.clone())
        .collect();
    state.network()?.change(game, profile, add, remove)
}

/// Aplica o pedido de um convidado. `Ok(None)`: o jogo está aberto ou o arquivo
/// dele ainda não veio; fica para depois.
pub fn apply_change(state: &AppState, asked: &Incoming) -> anyhow::Result<Option<Applied>> {
    let catalog = state.catalog()?;
    let info = supported(&catalog, &asked.game_id)?;
    if detect::running(&info.exe_names) {
        return Ok(None);
    }
    // O `.zip` vem do PC de quem pediu; sem o app dele aberto, fica para depois.
    let Some(files) = state.network()?.change_files(asked) else {
        return Ok(None);
    };
    let mut index = state.index(info, false)?;
    // O convidado pode ter um mod publicado depois da nossa última atualização.
    let listed = |m: &PackMod| {
        m.local || index.get(&m.full_name).and_then(|p| p.version(&m.version)).is_some()
    };
    if !asked.change.add.iter().all(listed) {
        index = state.index(info, true).unwrap_or(index);
    }
    let _lock = state.writing.lock().unwrap();
    let mut profile = Profile::open(&state.data, &asked.game_id, &asked.profile)?;
    ensure_editable(&profile)?;
    let env = state.env(&catalog, info);
    let applied = community::apply(&env, &index, &mut profile, &asked.change, &files)?;
    state.network()?.finish_change(&asked.change.id)?;
    Ok(Some(applied))
}

/// Quem pode pôr e tirar mods deste perfil; lista vazia desliga.
#[tauri::command(async)]
pub fn set_community(
    state: State<AppState>,
    game: String,
    profile: String,
    members: Vec<String>,
    files: bool,
) -> Reply<()> {
    open_profile(&state, &game, &profile).map_err(text)?;
    {
        let _lock = state.writing.lock().unwrap();
        let node = state.network().map_err(text)?;
        node.set_members(&game, &profile, &members).map_err(text)?;
        node.set_accept_files(&game, &profile, files).map_err(text)?;
    }
    match publish(&state).into_iter().find(|(name, _)| *name == profile) {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

#[derive(Serialize)]
pub struct InstalledView {
    #[serde(flatten)]
    info: InstalledMod,
    /// Versão mais nova, se já temos a lista carregada e há uma.
    update: Option<String>,
    /// Dependências que faltam ou estão desligadas.
    #[serde(flatten)]
    broken: Broken,
}

#[tauri::command(async)]
pub fn installed(state: State<AppState>, game: String, profile: String) -> Reply<Vec<InstalledView>> {
    let (catalog, profile) = open_profile(&state, &game, &profile).map_err(text)?;
    // Só perfil com mod da loja precisa da lista, para saber o que tem novo.
    let index = supported(&catalog, &game)
        .ok()
        .filter(|_| profile.mods.iter().any(|m| !m.local))
        .and_then(|g| state.index(g, false).ok());
    let mods = &profile.mods;
    Ok(mods
        .iter()
        .cloned()
        .map(|info| {
            let update = index
                .as_ref()
                .filter(|_| !info.local)
                .and_then(|i| i.get(&info.full_name)?.latest())
                .filter(|v| version_key(&v.version_number) > version_key(&info.version))
                .map(|v| v.version_number.clone());
            let broken = broken_dependencies(mods, &info);
            InstalledView { info, update, broken }
        })
        .collect())
}

#[tauri::command(async)]
pub fn search(state: State<AppState>, game: String, query: Query) -> Reply<Page> {
    let catalog = state.catalog().map_err(text)?;
    let game = supported(&catalog, &game).map_err(text)?;
    Ok(state.index(game, false).map_err(text)?.search(&query))
}

#[tauri::command(async)]
pub fn refresh_mods(state: State<AppState>, game: String) -> Reply<usize> {
    let catalog = state.catalog().map_err(text)?;
    let game = supported(&catalog, &game).map_err(text)?;
    Ok(state.index(game, true).map_err(text)?.len())
}

#[derive(Serialize)]
pub struct Done {
    installed: usize,
    missing: Vec<String>,
}

impl From<Outcome> for Done {
    fn from(o: Outcome) -> Done {
        Done {
            installed: o.installed,
            missing: o.missing,
        }
    }
}

fn install_wants(
    state: &AppState,
    game: &str,
    profile: &str,
    wants: impl FnOnce(&Profile) -> Vec<Want>,
) -> anyhow::Result<Done> {
    let catalog = state.catalog()?;
    let game_info = supported(&catalog, game)?;
    let index = state.index(game_info, false)?;
    let _lock = state.writing.lock().unwrap();
    let name = profile;
    let mut profile = Profile::open(&state.data, game, name)?;
    ensure_mods_editable(&profile)?;
    let wants = wants(&profile);
    let before = profile.mods.clone();
    let outcome = manager::install(
        &state.env(&catalog, game_info),
        &index,
        &mut profile,
        &wants,
        &|done, total, name| state.progress(done, total, name),
    );
    // Mesmo parando no meio, o que entrou vai para o dono.
    tell_owner(state, game, name, &before)?;
    Ok(outcome?.into())
}

/// `version`: `None` é a mais nova; uma antiga fica presa.
#[tauri::command(async)]
pub fn install_mod(
    state: State<AppState>,
    game: String,
    profile: String,
    full_name: String,
    version: Option<String>,
) -> Reply<Done> {
    let run = || -> anyhow::Result<Done> {
        let catalog = state.catalog()?;
        let info = supported(&catalog, &game)?;
        let index = state.index(info, false)?;
        let _lock = state.writing.lock().unwrap();
        let name = profile;
        let mut profile = Profile::open(&state.data, &game, &name)?;
        ensure_mods_editable(&profile)?;
        let before = profile.mods.clone();
        let outcome = manager::install_version(
            &state.env(&catalog, info),
            &index,
            &mut profile,
            &full_name,
            version.as_deref(),
            &|done, total, name| state.progress(done, total, name),
        );
        tell_owner(&state, &game, &name, &before)?;
        Ok(outcome?.into())
    };
    run().map_err(text)
}

#[tauri::command(async)]
pub fn mod_versions(state: State<AppState>, game: String, full_name: String) -> Reply<Vec<String>> {
    let catalog = state.catalog().map_err(text)?;
    let info = supported(&catalog, &game).map_err(text)?;
    Ok(state.index(info, false).map_err(text)?.versions(&full_name))
}

#[tauri::command(async)]
pub fn update_all(state: State<AppState>, game: String, profile: String) -> Reply<Done> {
    install_wants(&state, &game, &profile, |p| {
        p.mods
            .iter()
            .filter(|m| !m.local && !m.held)
            .map(|m| Want {
                full_name: m.full_name.clone(),
                version: None,
            })
            .collect()
    })
    .map_err(text)
}

/// Devolve o nome do mod, ou `None` se a pessoa fechou a janela de arquivo.
#[tauri::command(async)]
pub fn install_local(state: State<AppState>, game: String, profile: String) -> Reply<Option<String>> {
    let Some(file) = rfd::FileDialog::new()
        .set_title("Escolha o .zip do mod")
        .add_filter("Mod compactado", &["zip"])
        .pick_file()
    else {
        return Ok(None);
    };
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let catalog = state.catalog().map_err(text)?;
    let info = supported(&catalog, &game).map_err(text)?;
    let _lock = state.writing.lock().unwrap();
    let name = profile;
    let mut profile = Profile::open(&state.data, &game, &name).map_err(text)?;
    let follow = Follow::load(&profile);
    let member = follow.as_ref().is_some_and(|f| f.community);
    match follow {
        Some(f) if member && !f.files => {
            return Err(format!("{} não aceita .zip neste modpack", f.owner_name));
        }
        Some(_) if member => {}
        _ => ensure_editable(&profile).map_err(text)?,
    }
    let added = manager::install_local(&state.env(&catalog, info), &mut profile, &bytes)
        .map_err(text)?;
    if member {
        // O dono busca o arquivo daqui quando receber o pedido.
        let wanted = profile.find(&added).map(community::wanted);
        let told = state
            .network()
            .and_then(|n| n.change(&game, &name, wanted.into_iter().collect(), Vec::new()));
        if let Err(error) = told {
            // Sem pedido, o perfil volta ao do dono na próxima sincronização.
            manager::uninstall(&mut profile, &added).map_err(text)?;
            if let Some(mut follow) = Follow::load(&profile) {
                follow.revision.clear();
                follow.save(&profile).map_err(text)?;
            }
            return Err(text(error));
        }
    }
    Ok(Some(added))
}

#[tauri::command(async)]
pub fn uninstall(state: State<AppState>, game: String, profile: String, full_name: String) -> Reply<()> {
    let _lock = state.writing.lock().unwrap();
    let name = profile;
    let (_, mut profile) = open_profile(&state, &game, &name).map_err(text)?;
    ensure_mods_editable(&profile).map_err(text)?;
    let before = profile.mods.clone();
    manager::uninstall(&mut profile, &full_name).map_err(text)?;
    tell_owner(&state, &game, &name, &before).map_err(text)
}

#[tauri::command(async)]
pub fn set_enabled(
    state: State<AppState>,
    game: String,
    profile: String,
    full_name: String,
    enabled: bool,
) -> Reply<()> {
    let _lock = state.writing.lock().unwrap();
    let (_, mut opened) = open_profile(&state, &game, &profile).map_err(text)?;
    ensure_mods_editable(&opened).map_err(text)?;
    let guest = Follow::load(&opened).filter(|f| f.community);
    if let Some(follow) = guest.as_ref().filter(|f| !f.toggles) {
        return Err(format!(
            "{} precisa atualizar o AsterLink para você ligar e desligar mods",
            follow.owner_name
        ));
    }
    manager::set_enabled(&mut opened, &full_name, enabled).map_err(text)?;
    if guest.is_some() {
        let toggle = Toggle {
            full_name: full_name.clone(),
            enabled,
        };
        let told = state
            .network()
            .and_then(|n| n.change_enabled(&game, &profile, vec![toggle]));
        if let Err(error) = told {
            // Sem pedido, o daqui volta a ser igual ao do dono.
            manager::set_enabled(&mut opened, &full_name, !enabled).map_err(text)?;
            return Err(text(error));
        }
    }
    Ok(())
}

/// Abre o jogo pela Steam no perfil pedido. `extra` vai depois dos argumentos
/// do carregador.
pub fn launch_game(
    state: &AppState,
    game: &str,
    profile: &str,
    modded: bool,
    extra: Vec<String>,
) -> anyhow::Result<()> {
    let (catalog, profile) = open_profile(state, game, profile)?;
    let info = supported(&catalog, game)?;
    let found = state.detected(&catalog);
    let app = found
        .get(game)
        .ok_or_else(|| anyhow!("não achei o jogo; escolha a pasta dele"))?;
    let steam = detect::steam_root().context("não achei a Steam")?;
    // O jogo vai precisar da memória.
    state.release_indexes(std::time::Duration::ZERO);
    // Antes de o jogo abrir: é o que os amigos recebem enquanto ele roda.
    if !detect::running(&info.exe_names) {
        let _lock = state.writing.lock().unwrap();
        let _ = modlink_core::pack::remember(game, &profile);
    }
    let mut args = if modded {
        launch::link(&profile.dir, &app.dir, &info.loader)?;
        launch::arguments(&info.loader, &profile.dir, true)
    } else {
        launch::arguments(&info.loader, &app.dir, false)
    };
    args.extend(extra);
    let since = SystemTime::now();
    launch::start(&steam, &app.appid, &args)?;
    // Só jogo com mod aparece na atividade dos amigos.
    let mods = profile.mods.iter().filter(|m| m.enabled).count();
    *state.playing.lock().unwrap() = (modded && mods > 0).then(|| {
        let activity = Activity {
            game_id: game.into(),
            profile: profile.name.clone(),
            mods,
        };
        Playing::new(activity, info.exe_names.clone())
    });
    // Só o BepInEx tem um registro que sabemos ler.
    if modded && info.loader == Loader::BepInEx {
        health::watch(
            state,
            health::Launched {
                game: game.into(),
                profile: profile.name.clone(),
                profile_dir: profile.dir.clone(),
                exe_names: info.exe_names.clone(),
                since,
            },
        );
    } else {
        health::forget(state);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn play(state: State<AppState>, game: String, profile: String, modded: bool) -> Reply<()> {
    launch_game(&state, &game, &profile, modded, Vec::new()).map_err(text)?;
    crate::party::host_is_playing(&state, &game, &profile, modded);
    Ok(())
}

#[derive(Serialize)]
pub struct Created {
    game: String,
    profile: String,
    #[serde(flatten)]
    done: Done,
}

fn create_from(state: &AppState, game: &str, recipe: &Recipe) -> anyhow::Result<Created> {
    let catalog = state.catalog()?;
    let info = supported(&catalog, game)?;
    let mut index = state.index(info, false)?;
    // O amigo pode ter um mod publicado depois da nossa última atualização.
    let outdated = recipe.mods.iter().any(|(name, version, _)| {
        index.get(name).and_then(|p| p.version(version)).is_none()
    });
    if outdated {
        index = state.index(info, true).unwrap_or(index);
    }
    let _lock = state.writing.lock().unwrap();
    let (profile, outcome) = manager::build_profile(
        &state.env(&catalog, info),
        &index,
        &state.data,
        recipe,
        &|done, total, name| state.progress(done, total, name),
    )?;
    Ok(Created {
        game: game.to_string(),
        profile,
        done: outcome.into(),
    })
}

#[tauri::command(async)]
pub fn import_code(state: State<AppState>, game: String, code: String) -> Reply<Created> {
    let run = || -> anyhow::Result<Created> {
        let imported = code::fetch_code(&state.http, &code)?;
        let recipe = Recipe {
            name: imported.name,
            mods: imported
                .mods
                .into_iter()
                .map(|m| (m.full_name, m.version, m.enabled))
                .collect(),
            configs: imported.configs,
        };
        create_from(&state, &game, &recipe)
    };
    run().map_err(text)
}

#[tauri::command(async)]
pub fn config_files(state: State<AppState>, game: String, profile: String) -> Reply<Vec<config::ConfigFile>> {
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    Ok(config::list(&opened))
}

#[derive(Serialize)]
pub struct ConfigView {
    /// Como estava ao abrir: salvar confere se ainda é o mesmo.
    text: String,
    entries: Vec<config::Entry>,
}

#[tauri::command(async)]
pub fn config_open(state: State<AppState>, game: String, profile: String, path: String) -> Reply<ConfigView> {
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    let content = config::read(&opened, &path).map_err(text)?;
    Ok(ConfigView {
        entries: config::entries(&content),
        text: content,
    })
}

#[derive(Deserialize)]
pub struct Change {
    section: String,
    key: String,
    value: String,
}

/// Grava uma configuração. `edit` recebe o texto aberto e devolve o novo.
/// `settings`: as opções mudadas, que num comunitário vão para o dono.
#[allow(clippy::too_many_arguments)]
fn save_config(
    state: &AppState,
    game: &str,
    profile: &str,
    path: &str,
    before: &str,
    settings: Option<Vec<Setting>>,
    edit: impl FnOnce() -> anyhow::Result<String>,
) -> anyhow::Result<()> {
    let _lock = state.writing.lock().unwrap();
    let (catalog, opened) = open_profile(state, game, profile)?;
    // Convidado de um comunitário muda opções, uma a uma; o resto de um perfil
    // seguido só se olha.
    let guest = Follow::load(&opened).filter(|f| f.community);
    match &guest {
        None => ensure_editable(&opened)?,
        Some(follow) => {
            let Some(settings) = &settings else {
                bail!("no modpack de outra pessoa, mude pelas opções, não como texto");
            };
            if !follow.settings {
                bail!("{} precisa atualizar o AsterLink para receber configurações", follow.owner_name);
            }
            if !settings.iter().all(Setting::valid) {
                bail!("essa configuração não pode ir para o modpack");
            }
        }
    }
    // O jogo grava por cima das configurações quando fecha.
    if detect::running(&supported(&catalog, game)?.exe_names) {
        bail!("feche o jogo antes de salvar");
    }
    config::write(&opened, path, before, &edit()?)?;
    if let (Some(_), Some(settings)) = (guest, settings) {
        state.network()?.change_settings(game, profile, settings)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn config_save_values(
    state: State<AppState>,
    game: String,
    profile: String,
    path: String,
    before: String,
    changes: Vec<Change>,
) -> Reply<()> {
    let settings = changes
        .iter()
        .map(|c| Setting {
            path: path.clone(),
            section: c.section.clone(),
            key: c.key.clone(),
            value: c.value.clone(),
        })
        .collect();
    save_config(&state, &game, &profile, &path, &before, Some(settings), || {
        changes
            .iter()
            .try_fold(before.clone(), |content, c| config::set(&content, &c.section, &c.key, &c.value))
    })
    .map_err(text)
}

#[tauri::command(async)]
pub fn config_save_text(
    state: State<AppState>,
    game: String,
    profile: String,
    path: String,
    before: String,
    content: String,
) -> Reply<()> {
    save_config(&state, &game, &profile, &path, &before, None, || Ok(content)).map_err(text)
}

#[derive(Serialize)]
pub struct ShareCode {
    code: String,
    /// Mods de fora da Thunderstore, que o código não leva.
    local: usize,
    /// Configurações grandes demais para ir junto.
    skipped: usize,
}

/// Gera um código do r2modman: o modpack vai para o servidor da Thunderstore.
#[tauri::command(async)]
pub fn export_code(state: State<AppState>, game: String, profile: String) -> Reply<ShareCode> {
    let run = || -> anyhow::Result<ShareCode> {
        let export = {
            let _lock = state.writing.lock().unwrap();
            let (_, opened) = open_profile(&state, &game, &profile)?;
            if opened.mods.iter().all(|m| m.local) {
                bail!("este modpack não tem mod da Thunderstore para mandar");
            }
            code::export_zip(&opened)?
        };
        Ok(ShareCode {
            code: code::upload(&state.http, &export.zip)?,
            local: export.local,
            skipped: export.skipped,
        })
    };
    run().map_err(text)
}

#[derive(Serialize)]
pub struct NetworkView {
    status: Status,
    friends: Vec<FriendView>,
    requests: Vec<FriendRequest>,
    /// Pedidos enviados que ainda não foram respondidos.
    outgoing: Vec<FriendView>,
}

#[tauri::command(async)]
pub fn network(state: State<AppState>) -> Reply<NetworkView> {
    let node = state.network().map_err(text)?;
    Ok(NetworkView {
        status: node.status(),
        friends: node.friends(),
        requests: node.requests(),
        outgoing: node.outgoing(),
    })
}

/// O nosso perfil, como os amigos veem.
#[tauri::command(async)]
pub fn my_card(state: State<AppState>) -> Reply<Card> {
    Ok(state.network().map_err(text)?.my_card())
}

/// Salva o perfil e devolve como ficou.
#[tauri::command(async)]
pub fn save_card(state: State<AppState>, card: Card) -> Reply<Card> {
    if !card.photo.is_empty() && card.clone().clean().photo.is_empty() {
        return Err("não deu para usar essa foto".into());
    }
    let node = state.network().map_err(text)?;
    node.set_card(card).map_err(text)?;
    Ok(node.my_card())
}

/// O código curto para mandar a um amigo.
#[tauri::command(async)]
pub fn my_code(state: State<AppState>) -> Reply<String> {
    Ok(state.network().map_err(text)?.my_code())
}

#[tauri::command(async)]
pub fn add_code(state: State<AppState>, code: String) -> Reply<FriendView> {
    if code.len() > 64 {
        return Err("código grande demais".into());
    }
    state.network().map_err(text)?.add_code(&code).map_err(text)
}

#[tauri::command(async)]
pub fn answer_request(state: State<AppState>, id: String, accept: bool) -> Reply<()> {
    state.network().map_err(text)?.answer(&id, accept).map_err(text)
}

#[tauri::command(async)]
pub fn unfriend(state: State<AppState>, id: String) -> Reply<()> {
    state.network().map_err(text)?.unfriend(&id).map_err(text)
}

/// Mede a ligação com um amigo: direta ou pelo servidor.
#[tauri::command(async)]
pub fn probe(state: State<AppState>, friend: String) -> Reply<Probe> {
    state
        .network()
        .map_err(text)?
        .probe(&friend, 8_000_000)
        .map_err(text)
}

#[tauri::command(async)]
pub fn friend_packs(state: State<AppState>, friend: String) -> Reply<Vec<PackInfo>> {
    state.network().map_err(text)?.remote_packs(&friend).map_err(text)
}

/// Os mods de um modpack de amigo, para olhar antes de seguir.
#[tauri::command(async)]
pub fn friend_mods(state: State<AppState>, friend: String, slot: String) -> Reply<Vec<PackMod>> {
    state.network().map_err(text)?.pack_mods(&friend, &slot).map_err(text)
}

#[derive(Serialize)]
pub struct FollowView {
    owner_name: String,
    profile: String,
    online: bool,
    trusted: bool,
    /// Já sincronizou pelo menos uma vez.
    synced: bool,
    skipped: Vec<String>,
    error: Option<String>,
    /// Sincronização automática ligada.
    auto: bool,
    /// O dono me convidou a pôr e tirar mods.
    community: bool,
    /// Mudanças minhas que o dono ainda não respondeu.
    pending: usize,
    /// Como convidado, posso mandar `.zip`.
    files: bool,
    /// Como convidado, posso mudar as configurações.
    settings: bool,
    /// Como convidado, posso ligar e desligar mods.
    toggles: bool,
}

#[derive(Serialize)]
pub struct ProfileInfo {
    shared: bool,
    follow: Option<FollowView>,
    /// Convidados a pôr e tirar mods deste perfil.
    members: Vec<String>,
    /// Aceito `.zip` deles.
    accept_files: bool,
}

#[tauri::command(async)]
pub fn profile_info(state: State<AppState>, game: String, profile: String) -> Reply<ProfileInfo> {
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    let node = state.network.as_ref().ok();
    let error = state
        .sync_errors
        .lock()
        .unwrap()
        .get(&format!("{game}/{profile}"))
        .cloned();
    let follow = Follow::load(&opened).map(|f| FollowView {
        online: node.is_some_and(|n| n.friends().iter().any(|x| x.id == f.owner && x.online)),
        owner_name: f.owner_name,
        profile: f.profile,
        trusted: f.from_friend,
        synced: !f.revision.is_empty(),
        skipped: f.skipped,
        error,
        auto: !f.paused,
        community: f.community,
        pending: f.pending.len(),
        files: f.community && f.files,
        settings: f.community && f.settings,
        toggles: f.community && f.toggles,
    });
    Ok(ProfileInfo {
        shared: node.is_some_and(|n| n.is_shared(&game, &profile)),
        members: node.map(|n| n.members(&game, &profile)).unwrap_or_default(),
        accept_files: node.is_some_and(|n| n.accept_files(&game, &profile)),
        follow,
    })
}

/// Manda ao servidor os perfis compartilhados que mudaram. Devolve
/// `(perfil, erro)` do que falhou.
pub fn publish(state: &AppState) -> Vec<(String, String)> {
    let (Ok(network), Ok(catalog)) = (&state.network, state.catalog()) else {
        return Vec::new();
    };
    let _lock = state.writing.lock().unwrap();
    network.publish_changed(&|game| {
        catalog
            .game(game)
            .is_some_and(|g| detect::running(&g.exe_names))
    })
}

#[tauri::command(async)]
pub fn set_shared(state: State<AppState>, game: String, profile: String, shared: bool) -> Reply<()> {
    open_profile(&state, &game, &profile).map_err(text)?;
    state
        .network()
        .map_err(text)?
        .set_shared(&game, &profile, shared)
        .map_err(text)?;
    match publish(&state).into_iter().find(|(name, _)| *name == profile) {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

/// Cria o perfil espelho. `trust`: aceitar mods do PC do amigo, de fora da
/// Thunderstore.
#[tauri::command(async)]
pub fn follow_pack(
    state: State<AppState>,
    friend: String,
    slot: String,
    trust: bool,
) -> Reply<String> {
    let run = || -> anyhow::Result<String> {
        let catalog = state.catalog()?;
        let node = state.network()?;
        let pack = node
            .remote_packs(&friend)?
            .into_iter()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow!("esse modpack não está mais compartilhado"))?;
        supported(&catalog, &pack.game_id)?;
        let _lock = state.writing.lock().unwrap();
        node.follow(&friend, &slot, trust, trust)
    };
    run().map_err(text)
}

#[tauri::command(async)]
pub fn set_auto_sync(state: State<AppState>, game: String, profile: String, auto: bool) -> Reply<()> {
    let _lock = state.writing.lock().unwrap();
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    Follow::set_paused(&opened, !auto).map_err(text)
}

/// Cópia do perfil para a pessoa mexer à vontade.
#[tauri::command(async)]
pub fn copy_profile(state: State<AppState>, game: String, profile: String) -> Reply<String> {
    let _lock = state.writing.lock().unwrap();
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    // De um amigo vira "meu"; um perfil próprio vira "cópia".
    let name = match Follow::load(&opened) {
        Some(follow) => format!("{} (meu)", follow.profile),
        None => format!("{profile} (cópia)"),
    };
    Profile::duplicate(&state.data, &game, &profile, &name)
        .map(|copy| copy.name)
        .map_err(text)
}

#[tauri::command(async)]
pub fn stop_following(state: State<AppState>, game: String, profile: String) -> Reply<()> {
    let _lock = state.writing.lock().unwrap();
    let (_, opened) = open_profile(&state, &game, &profile).map_err(text)?;
    Follow::stop(&opened).map_err(text)?;
    state
        .sync_errors
        .lock()
        .unwrap()
        .remove(&format!("{game}/{profile}"));
    Ok(())
}

/// Atualiza um perfil espelho. `force` confere tudo de novo, mesmo sem mudança.
pub fn sync_one(
    state: &AppState,
    game: &str,
    profile: &str,
    force: bool,
) -> anyhow::Result<Option<Report>> {
    let catalog = state.catalog()?;
    let info = supported(&catalog, game)?;
    let opened = Profile::open(&state.data, game, profile)?;
    let follow = Follow::load(&opened).ok_or_else(|| anyhow!("este perfil não segue ninguém"))?;
    if follow.on_hold(force) {
        return Ok(None);
    }
    let node = state.network()?;
    if !force {
        // Confere antes, sem travar os outros perfis enquanto a rede responde.
        let current = node
            .remote_packs(&follow.owner)?
            .into_iter()
            .any(|p| p.slot == follow.slot && p.revision == follow.revision);
        if current {
            return Ok(None);
        }
    }
    if detect::running(&info.exe_names) {
        bail!("feche o {} para atualizar o modpack", info.name);
    }
    let _lock = state.writing.lock().unwrap();
    if force {
        node.retry_pending(game, profile);
        let mut again = follow;
        again.revision.clear();
        again.save(&opened)?;
    }
    let index = |pack: &Pack| {
        let mut index = state.index(info, false).ok();
        // O amigo pode ter um mod publicado depois da nossa última atualização.
        let outdated = pack.mods.iter().any(|m| {
            !m.local
                && index
                    .as_ref()
                    .and_then(|i| i.get(&m.full_name)?.version(&m.version))
                    .is_none()
        });
        if outdated {
            index = state.index(info, true).ok().or(index);
        }
        index
    };
    node.sync(
        &state.env(&catalog, info),
        profile,
        force,
        &index,
        &|done, total, name| state.progress(done, total, name),
    )
}

#[tauri::command(async)]
pub fn sync_profile(
    state: State<AppState>,
    game: String,
    profile: String,
    force: bool,
) -> Reply<Option<Report>> {
    let result = sync_one(&state, &game, &profile, force).map_err(text);
    let key = format!("{game}/{profile}");
    let mut errors = state.sync_errors.lock().unwrap();
    match &result {
        Ok(_) => errors.remove(&key),
        Err(error) => errors.insert(key, error.clone()),
    };
    result
}

#[derive(Serialize)]
pub struct UpdateView {
    version: String,
    /// Só quem veio do instalador troca os próprios arquivos.
    installable: bool,
}

fn update_base() -> String {
    std::env::var("MODLINK_UPDATE_URL").unwrap_or_else(|_| update::RELEASES.into())
}

fn install_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("desinstalar.exe").is_file().then_some(dir)
}

#[tauri::command(async)]
pub fn check_update(app: AppHandle, state: State<AppState>) -> Reply<Option<UpdateView>> {
    let current = app.package_info().version.to_string();
    let found = update::find(&update_base(), &current).map_err(text)?;
    *state.update.lock().unwrap() = found.clone();
    Ok(found.map(|u| UpdateView {
        version: u.version,
        installable: install_dir().is_some(),
    }))
}

/// Baixa o instalador assinado, fecha o app e deixa o instalador trocar tudo.
#[tauri::command(async)]
pub fn install_update(app: AppHandle, state: State<AppState>) -> Reply<()> {
    let run = || -> anyhow::Result<()> {
        let found = state.update.lock().unwrap().clone();
        let found = found.ok_or_else(|| anyhow!("nenhuma atualização encontrada"))?;
        let dir = install_dir().ok_or_else(|| anyhow!("este app não veio do instalador"))?;
        let bytes = update::installer(&update_base(), &found)?;
        let file = std::env::temp_dir().join(format!("AsterLink-atualizar-{}.exe", found.version));
        std::fs::write(&file, bytes)?;
        // Ninguém pode estar gravando um perfil quando o app fechar.
        let _lock = state.writing.lock().unwrap();
        // O /D do instalador vai por último e sem aspas.
        Command::new(&file)
            .args(["/S", "/ATUALIZAR"])
            .raw_arg(format!("/D={}", dir.display()))
            .spawn()?;
        app.exit(0);
        Ok(())
    };
    run().map_err(text)
}

#[tauri::command(async)]
pub fn open_url(url: String) -> Reply<()> {
    if !url.starts_with("https://") {
        return Err("endereço recusado".into());
    }
    open::that(url).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn open_folder(state: State<AppState>, game: String, profile: String) -> Reply<()> {
    let (_, profile) = open_profile(&state, &game, &profile).map_err(text)?;
    open::that(profile.dir).map_err(|e| e.to_string())
}
