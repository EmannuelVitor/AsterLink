//! Estado do app: configurações, catálogo, listas de mods e rede.

use crate::activity::Playing;
use crate::health::Health;
use crate::party::Run;
use anyhow::{anyhow, Context, Result};
use modlink_core::catalog::{Catalog, Game, SCHEMA_URL};
use modlink_core::detect::{self, SteamApp};
use modlink_core::http::{Fetch, Http};
use modlink_core::manager::InstallEnv;
use modlink_core::net::{Config, Node};
use modlink_core::store::{Index, Indexes};
use modlink_core::update::Update;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const CATALOG_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const INDEX_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub player_name: String,
    pub visible: bool,
    /// Endereço do servidor de amigos.
    pub server_url: String,
    /// O último endereço que veio no instalador, para não passar por cima do
    /// que a pessoa mudar depois.
    pub installer_server: String,
    /// Fechar a janela guarda o app na bandeja.
    pub tray: bool,
    /// Já avisamos uma vez para onde a janela vai.
    pub tray_told: bool,
    /// Avisos do Windows de mensagem, pedido e convite.
    pub notify: bool,
    /// Pastas escolhidas à mão, quando a detecção não acha o jogo.
    pub game_dirs: HashMap<String, PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            player_name: std::env::var("COMPUTERNAME")
                .unwrap_or_else(|_| "Jogador".into())
                .chars()
                .take(40)
                .collect(),
            visible: true,
            server_url: String::new(),
            installer_server: String::new(),
            tray: true,
            tray_told: false,
            notify: true,
            game_dirs: HashMap::new(),
        }
    }
}

/// O instalador dos amigos deixa `servidor.txt` ao lado do programa.
fn installer_file() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    fs::read_to_string(exe.with_file_name("servidor.txt")).ok()
}

fn use_installer_server(settings: &mut Settings, file: Option<String>) {
    let Some(text) = file else { return };
    let address = text.trim_start_matches('\u{feff}').trim();
    if address.is_empty() || address == settings.installer_server {
        return;
    }
    settings.installer_server = address.to_string();
    settings.server_url = address.to_string();
}

pub struct AppState {
    pub data: PathBuf,
    pub handle: AppHandle,
    pub http: Http,
    pub settings: Mutex<Settings>,
    catalog: Mutex<Option<Arc<Catalog>>>,
    indexes: Mutex<Indexes>,
    pub network: Result<Node, String>,
    /// Último erro de sincronização de cada perfil ("jogo/perfil").
    pub sync_errors: Mutex<HashMap<String, String>>,
    /// Versão nova já conferida, esperando o clique.
    pub update: Mutex<Option<Update>>,
    /// Só uma alteração de perfil por vez.
    pub writing: Mutex<()>,
    pub party: Mutex<Run>,
    pub health: Mutex<Health>,
    /// Jogo aberto daqui com mods, para os amigos verem.
    pub playing: Mutex<Option<Playing>>,
}

fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("MODLINK_DATA_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let appdata = std::env::var_os("APPDATA").ok_or_else(|| anyhow!("sem pasta APPDATA"))?;
    Ok(PathBuf::from(appdata).join("AsterLink"))
}

fn fresh(path: &Path, ttl: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < ttl))
}

impl AppState {
    pub fn start(handle: AppHandle) -> Result<AppState> {
        let data = data_dir()?;
        fs::create_dir_all(&data)?;
        let mut settings: Settings = fs::read_to_string(data.join("settings.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        use_installer_server(&mut settings, installer_file());
        // A variável serve para testar contra um servidor neste PC.
        if let Ok(url) = std::env::var("MODLINK_SERVER") {
            settings.server_url = url;
        }

        let events = handle.clone();
        let config = Config {
            data: data.clone(),
            name: settings.player_name.clone(),
            server: settings.server_url.clone(),
            // A variável só serve para testar sem servidores de verdade.
            stun: match std::env::var("MODLINK_STUN") {
                Ok(list) => list.split(',').map(str::to_string).collect(),
                Err(_) => modlink_core::stun::SERVERS.map(str::to_string).to_vec(),
            },
            direct: true,
        };
        let network = Node::start(config, move || {
            let _ = events.emit("net-changed", ());
        })
        .map_err(|e| format!("{e:#}"));
        if let Ok(network) = &network {
            network.set_visible(settings.visible);
        }

        let state = AppState {
            data,
            handle,
            http: Http::default(),
            settings: Mutex::new(settings),
            catalog: Mutex::new(None),
            indexes: Mutex::default(),
            network,
            sync_errors: Mutex::new(HashMap::new()),
            update: Mutex::new(None),
            writing: Mutex::new(()),
            party: Mutex::default(),
            health: Mutex::default(),
            playing: Mutex::default(),
        };
        state.save_settings()?;
        Ok(state)
    }

    pub fn save_settings(&self) -> Result<()> {
        let text = serde_json::to_vec_pretty(&*self.settings.lock().unwrap())?;
        fs::write(self.data.join("settings.json"), text).context("não deu para salvar os ajustes")
    }

    pub fn network(&self) -> Result<&Node> {
        self.network.as_ref().map_err(|e| anyhow!("{e}"))
    }

    pub fn catalog(&self) -> Result<Arc<Catalog>> {
        let mut cached = self.catalog.lock().unwrap();
        if let Some(catalog) = cached.as_ref() {
            return Ok(catalog.clone());
        }
        let file = self.data.join("catalog.json");
        let stored = || {
            fs::read_to_string(&file)
                .ok()
                .and_then(|t| Catalog::parse(&t).ok())
        };
        let catalog = match stored().filter(|_| fresh(&file, CATALOG_TTL)) {
            Some(catalog) => catalog,
            None => match self.download_catalog(&file) {
                Ok(catalog) => catalog,
                // Sem internet, a cópia antiga serve.
                Err(error) => stored().ok_or(error)?,
            },
        };
        let catalog = Arc::new(catalog);
        *cached = Some(catalog.clone());
        Ok(catalog)
    }

    fn download_catalog(&self, file: &Path) -> Result<Catalog> {
        let text = String::from_utf8(self.http.get(SCHEMA_URL)?)?;
        let catalog = Catalog::parse(&text).context("catálogo de jogos em formato inesperado")?;
        fs::write(file, text)?;
        Ok(catalog)
    }

    pub fn detected(&self, catalog: &Catalog) -> HashMap<String, SteamApp> {
        let apps = detect::steam_root()
            .map(|root| detect::scan_steam(&root))
            .unwrap_or_default();
        let mut found = detect::match_games(catalog, &apps);
        for (id, dir) in &self.settings.lock().unwrap().game_dirs {
            let appid = catalog.game(id).and_then(|g| g.steam_ids.first());
            if let (Some(appid), true) = (appid, dir.is_dir()) {
                found.insert(
                    id.clone(),
                    SteamApp {
                        appid: appid.clone(),
                        dir: dir.clone(),
                    },
                );
            }
        }
        found
    }

    pub fn index(&self, game: &Game, force: bool) -> Result<Arc<Index>> {
        let released = {
            let mut held = self.indexes.lock().unwrap();
            if !force {
                if let Some(index) = held.get(&game.id, Instant::now()) {
                    return Ok(index);
                }
            }
            held.released(&game.id)
        };
        let dir = self.data.join("games").join(&game.id).join("index");
        let stamp = dir.join("done");
        let load = || -> Result<Index> {
            let count: usize = fs::read_to_string(&stamp)?.trim().parse()?;
            let mut index = Index::default();
            for i in 0..count {
                index.add_chunk(&fs::read_to_string(dir.join(format!("{i}.json")))?)?;
            }
            Ok(index)
        };
        let download = || -> Result<Index> {
            fs::create_dir_all(&dir)?;
            let mut count = 0;
            let index = Index::download(&self.http, &game.index_url, |i, chunk| {
                count = i + 1;
                Ok(fs::write(dir.join(format!("{i}.novo")), chunk)?)
            })?;
            // Só troca o que está em disco depois de baixar tudo.
            let _ = fs::remove_file(&stamp);
            for i in 0..count {
                let new = dir.join(format!("{i}.novo"));
                fs::rename(new, dir.join(format!("{i}.json")))?;
            }
            fs::write(&stamp, count.to_string())?;
            Ok(index)
        };
        // Solta para poupar memória, volta do disco sem baixar de novo.
        let index = if !force && (released || fresh(&stamp, INDEX_TTL)) {
            load().or_else(|_| download())
        } else {
            match download() {
                Ok(index) => Ok(index),
                Err(error) if !force => load().map_err(|_| error),
                Err(error) => Err(error),
            }
        }
        .context("não deu para carregar a lista de mods")?;
        let index = Arc::new(index);
        self.indexes
            .lock()
            .unwrap()
            .put(&game.id, index.clone(), Instant::now());
        Ok(index)
    }

    /// Solta as listas de mods paradas há `idle`.
    pub fn release_indexes(&self, idle: Duration) {
        self.indexes.lock().unwrap().release(idle, Instant::now());
    }

    pub fn env<'a>(&'a self, catalog: &'a Catalog, game: &'a Game) -> InstallEnv<'a> {
        InstallEnv {
            catalog,
            game,
            fetch: &self.http,
            cache: self.data.join("cache"),
        }
    }

    pub fn progress(&self, done: usize, total: usize, name: &str) {
        let _ = self.handle.emit("progress", (done, total, name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endereco_que_veio_no_instalador() {
        let mut settings = Settings::default();
        let first = "https://a.workers.dev/chave-um";
        use_installer_server(&mut settings, Some(format!("  {first}\r\n")));
        assert_eq!(settings.server_url, first);
        // Quem muda o endereço à mão continua com o que escolheu.
        settings.server_url = "https://meu.workers.dev/minha".into();
        use_installer_server(&mut settings, Some(first.into()));
        assert_eq!(settings.server_url, "https://meu.workers.dev/minha");
        // Instalar de novo com outra chave vale.
        let second = "https://a.workers.dev/chave-dois";
        use_installer_server(&mut settings, Some(second.into()));
        assert_eq!(settings.server_url, second);
        // O instalador público não traz endereço.
        use_installer_server(&mut settings, None);
        use_installer_server(&mut settings, Some("   ".into()));
        assert_eq!(settings.server_url, second);
    }
}
