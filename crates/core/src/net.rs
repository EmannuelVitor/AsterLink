//! Amigos e presença. Quem diz quem é amigo, quem está online e qual é a
//! versão de um modpack é o servidor; nomes e conteúdos vão cifrados.

use crate::direct::{Endpoint, GIVE_UP};
use crate::card::Card;
use crate::community::{self as rules, Circle};
use crate::link::{pair_code, sha256, Identity};
use crate::manager::{self, InstallEnv};
use crate::pack::{Pack, PackMod, MAX_PACK_BYTES};
use crate::profile::{Profile, LOCAL_DIR};
use crate::server::{Client, Event};
use crate::store::Index;
use crate::sync::{self, Follow, Report};
use anyhow::{anyhow, bail, Context, Result};
use modlink_proto::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

mod chat;
mod community;
mod activity;
mod party;

pub use crate::server::Status;
pub use modlink_proto::{Activity, MAX_FRIENDS, MAX_PARTY};

/// Maior arquivo que um amigo manda ao outro.
const MAX_FILE: u64 = 200 * 1024 * 1024;
const MAX_PROBE: u64 = 16 * 1024 * 1024;
/// Maior perfil (foto e textos) que se aceita de um amigo.
const MAX_CARD: u64 = 200 * 1024;
/// Onde ficam o nosso perfil e os dos amigos.
const MY_CARD: &str = "card.json";
const CARDS: &str = "cards";
/// Depois de uma falha, quanto esperar para pedir o perfil de novo (dobra até o teto).
const CARD_RETRY: Duration = Duration::from_secs(30);
const CARD_RETRY_MAX: Duration = Duration::from_secs(10 * 60);
/// Quantos pedidos de amigos são atendidos ao mesmo tempo.
const MAX_SERVING: usize = 4;
/// Passagem pelo servidor: pedaços cifrados, confirmados de tempos em tempos.
const CHUNK: usize = 64 * 1024;
const WINDOW: u32 = 16;
const ACK_EVERY: u32 = 8;
const STALL: Duration = Duration::from_secs(30);
const MAX_RELAY_PROBE: u64 = 2_000_000;
const CHUNK_FRAME: u8 = 0;
const ACK_FRAME: u8 = 1;
/// Sem caminho direto, não adianta tentar de novo a cada arquivo.
const NO_PATH_FOR: Duration = Duration::from_secs(60);
/// De quanto em quanto tempo insistir num arquivo que o dono não entregou.
const RETRY_PENDING: Duration = Duration::from_secs(5 * 60);

/// Uma sincronização que ficou faltando arquivo.
struct Pending {
    revision: String,
    owner_online: bool,
    at: Instant,
}

/// Como está o pedido do perfil de um amigo desde que ele apareceu.
struct CardTry {
    done: bool,
    failures: u32,
    at: Instant,
}

impl CardTry {
    fn waiting(&self) -> bool {
        let wait = match self.failures {
            0 => Duration::ZERO,
            n => CARD_RETRY
                .saturating_mul(1 << (n - 1).min(8))
                .min(CARD_RETRY_MAX),
        };
        self.done || self.at.elapsed() < wait
    }
}

/// O que chega para um pedido nosso.
enum Incoming {
    Signal(Body),
    Chunk { index: u32, last: bool, data: Vec<u8> },
}

/// Resultado de um teste de ligação.
#[derive(Debug, Clone, Serialize)]
pub struct Probe {
    /// "direct" ou "server".
    pub via: &'static str,
    pub connect_ms: u128,
    pub bytes: u64,
    pub megabytes_per_second: f64,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub data: PathBuf,
    pub name: String,
    /// Endereço do servidor. Vazio = ainda não configurado.
    pub server: String,
    /// Servidores STUN (`host:porta`), para o atalho direto.
    pub stun: Vec<String>,
    /// Tentar mandar arquivos direto de um PC ao outro.
    pub direct: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FriendView {
    pub id: String,
    pub name: String,
    pub online: bool,
    /// Os 6 dígitos que os dois veem.
    pub code: String,
    /// Foto, cor, frase e jogo favorito, como chegaram da última vez.
    pub card: Card,
    /// Mensagens do chat ainda não vistas.
    pub unread: u32,
    /// A mensagem mais nova da conversa, para a prévia na tela.
    pub last: Option<crate::chat::Message>,
    /// Quantos modpacks o servidor diz que este amigo compartilha com a gente.
    pub slots: usize,
    /// O que ele está jogando com mods agora.
    pub playing: Option<Activity>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FriendRequest {
    pub id: String,
    pub name: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Known {
    id: String,
    name: String,
}

/// Um modpack de um amigo, já aberto.
#[derive(Debug, Clone, Serialize)]
pub struct PackInfo {
    pub slot: String,
    pub game_id: String,
    pub profile: String,
    pub revision: String,
    pub mods: usize,
    /// Fui convidado a pôr e tirar mods.
    pub community: bool,
}

/// Um perfil deste PC que os amigos podem seguir.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Shared {
    game_id: String,
    profile: String,
    /// Identificador no servidor.
    slot: String,
    /// O que foi publicado por último.
    revision: String,
    generation: u64,
    readers: BTreeSet<String>,
    /// Ligado por uma party: sai quando ela acaba.
    temporary: bool,
    /// Resumo dos convidados e pedidos atendidos que foram publicados.
    circle: String,
}

/// O que este PC lembra entre uma abertura e outra (`friends.json`).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    /// Para mostrar os amigos sem conexão.
    known: Vec<Known>,
    /// O nome que os amigos têm de nós.
    announced: String,
    shared: Vec<Shared>,
    /// Compartilhamentos desligados que o servidor ainda precisa apagar.
    removed: Vec<String>,
}

struct Inner {
    identity: Identity,
    secret: Secret,
    data: PathBuf,
    name: Mutex<String>,
    book: Mutex<Book>,
    client: OnceLock<Client>,
    /// Uma publicação por vez.
    publishing: Mutex<()>,
    stun: Vec<String>,
    direct: bool,
    /// Pedidos nossos esperando a resposta do amigo, por número.
    waiting: Mutex<HashMap<u32, (String, Sender<Incoming>)>>,
    /// Arquivos que estamos mandando pelo servidor, esperando confirmação.
    sending: Mutex<HashMap<(String, u32), Sender<u32>>>,
    /// Quando o direto com cada amigo falhou.
    no_path: Mutex<HashMap<String, Instant>>,
    visible: AtomicBool,
    /// Perfis com arquivo faltando, por "jogo/perfil".
    pending: Mutex<HashMap<String, Pending>>,
    /// Perfis dos amigos já pedidos.
    cards: Mutex<HashMap<String, CardTry>>,
    serving: AtomicUsize,
    party: Mutex<party::Parties>,
    /// Uma mudança da party por vez, da foto do estado até o envio.
    party_order: Mutex<()>,
    /// O que cada amigo disse que está jogando.
    seen: Mutex<HashMap<String, Activity>>,
    /// O que já contamos a cada um, e quando.
    told: Mutex<HashMap<String, (Option<Activity>, Instant)>>,
    /// Um de cada vez mexe nos históricos de conversa.
    chats: Mutex<()>,
    on_change: Box<dyn Fn() + Send + Sync>,
}

pub struct Node {
    inner: Arc<Inner>,
}

impl Node {
    pub fn start(config: Config, on_change: impl Fn() + Send + Sync + 'static) -> Result<Node> {
        fs::create_dir_all(&config.data)?;
        let identity = Identity::load_or_create(&config.data.join("identity.key"))?;
        let mut book: Book = match fs::read(config.data.join("friends.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("friends.json danificado")?,
            Err(_) => Book::default(),
        };
        // O que uma party ligou não sobrevive ao app fechado.
        let (left, shared): (Vec<_>, Vec<_>) = book.shared.drain(..).partition(|s| s.temporary);
        book.shared = shared;
        for old in left.into_iter().filter(|s| s.generation > 0) {
            book.removed.push(old.slot);
        }
        // Compartilhados pela versão anterior ainda não têm identificador.
        for shared in book.shared.iter_mut().filter(|s| s.slot.is_empty()) {
            shared.slot = hex_encode(&random_bytes::<16>());
        }
        let name = clean_name(&config.name);
        if book.announced.is_empty() {
            book.announced = name.clone();
        }
        let inner = Arc::new(Inner {
            secret: identity.secret()?,
            identity,
            data: config.data,
            name: Mutex::new(name),
            book: Mutex::new(book),
            client: OnceLock::new(),
            publishing: Mutex::new(()),
            stun: config.stun,
            direct: config.direct,
            waiting: Mutex::default(),
            sending: Mutex::default(),
            no_path: Mutex::default(),
            visible: AtomicBool::new(true),
            pending: Mutex::default(),
            cards: Mutex::default(),
            serving: AtomicUsize::new(0),
            party: Mutex::default(),
            party_order: Mutex::default(),
            seen: Mutex::default(),
            told: Mutex::default(),
            chats: Mutex::default(),
            on_change: Box::new(on_change),
        });
        let weak: Weak<Inner> = Arc::downgrade(&inner);
        let client = Client::start(
            config.server,
            inner.secret.clone(),
            Box::new(move |event| {
                if let Some(inner) = weak.upgrade() {
                    Inner::event(&inner, event);
                }
            }),
        );
        let _ = inner.client.set(client);
        Ok(Node { inner })
    }

    pub fn id(&self) -> &str {
        &self.inner.identity.id
    }

    pub fn status(&self) -> Status {
        self.inner.client().status()
    }

    pub fn set_server(&self, url: &str) -> Result<()> {
        crate::server::check_url(url)?;
        self.inner.client().set_url(url.trim());
        (self.inner.on_change)();
        Ok(())
    }

    pub fn set_name(&self, name: &str) {
        *self.inner.name.lock().unwrap() = clean_name(name);
        self.inner.announce();
    }

    /// Invisível: aparece como offline e não entrega arquivos.
    pub fn set_visible(&self, visible: bool) {
        self.inner.visible.store(visible, Ordering::SeqCst);
        self.inner.client().set_visible(visible);
    }

    /// O código curto que se manda para um amigo. Não muda.
    pub fn my_code(&self) -> String {
        code_of(self.id()).unwrap_or_default()
    }

    /// Manda um pedido de amizade ao dono do código.
    pub fn add_code(&self, code: &str) -> Result<FriendView> {
        let code = normalize_code(code).ok_or_else(|| anyhow!("código inválido"))?;
        if code == self.my_code() {
            bail!("esse é o seu próprio código; cole o que a outra pessoa mandou");
        }
        let Reply::Found { id } = self
            .inner
            .client()
            .request(ClientMsg::Lookup { code: code.clone() })?
        else {
            bail!("resposta inesperada");
        };
        // O código vem da chave: o servidor não tem como trocar a pessoa.
        if code_of(&id).ok().as_ref() != Some(&code) {
            bail!("o servidor devolveu a pessoa errada; não confie nesse servidor");
        }
        let name = self.inner.sealed_name(&id)?;
        self.inner.client().request(ClientMsg::Invite {
            to: id.clone(),
            name,
        })?;
        Ok(FriendView {
            code: pair_code(self.id(), &id),
            name: code,
            online: false,
            card: Card::default(),
            unread: 0,
            last: None,
            slots: 0,
            playing: None,
            id,
        })
    }

    pub fn answer(&self, id: &str, accept: bool) -> Result<()> {
        let name = self.inner.sealed_name(id)?;
        self.inner.client().request(ClientMsg::Answer {
            from: id.to_string(),
            accept,
            name,
        })?;
        Ok(())
    }

    pub fn unfriend(&self, id: &str) -> Result<()> {
        self.inner.client().request(ClientMsg::Remove {
            friend: id.to_string(),
        })?;
        self.clear_chat(id)?;
        Ok(())
    }

    pub fn friends(&self) -> Vec<FriendView> {
        let view = |id: &str, name: String, online, slots| {
            let mut history = self.inner.history(id);
            FriendView {
                code: pair_code(self.id(), id),
                id: id.to_string(),
                name,
                online,
                card: self.friend_card(id),
                unread: history.unread,
                last: history.messages.pop(),
                slots,
                playing: online
                    .then(|| self.inner.seen.lock().unwrap().get(id).cloned())
                    .flatten(),
            }
        };
        if self.status() == Status::Online {
            let current = self.inner.client().view();
            current
                .friends
                .iter()
                .map(|f| {
                    let name = self.inner.open_name(&f.id, &f.name);
                    view(&f.id, name, f.online, f.slots.len())
                })
                .collect()
        } else {
            let book = self.inner.book.lock().unwrap();
            book.known
                .iter()
                .map(|f| view(&f.id, f.name.clone(), false, 0))
                .collect()
        }
    }

    pub fn requests(&self) -> Vec<FriendRequest> {
        self.inner
            .client()
            .view()
            .incoming
            .iter()
            .map(|r| FriendRequest {
                code: pair_code(self.id(), &r.id),
                name: self.inner.open_name(&r.id, &r.name),
                id: r.id.clone(),
            })
            .collect()
    }

    /// Pedidos enviados e ainda sem resposta. Do outro só se sabe o código.
    pub fn outgoing(&self) -> Vec<FriendView> {
        self.inner
            .client()
            .view()
            .outgoing
            .iter()
            .map(|id| FriendView {
                code: pair_code(self.id(), id),
                name: code_of(id).unwrap_or_default(),
                online: false,
                card: Card::default(),
                unread: 0,
                last: None,
                slots: 0,
                playing: None,
                id: id.clone(),
            })
            .collect()
    }
}

impl Node {
    pub fn my_card(&self) -> Card {
        self.inner.my_card()
    }

    /// Salva o nosso perfil e avisa os amigos que estão online.
    pub fn set_card(&self, card: Card) -> Result<()> {
        let inner = &self.inner;
        card.clean().save(&inner.data.join(MY_CARD))?;
        if !inner.direct || !inner.visible.load(Ordering::SeqCst) {
            return Ok(());
        }
        for friend in inner.client().view().friends.iter().filter(|f| f.online) {
            if let Ok(body) = inner.seal_body(&friend.id, &Body::Changed {}) {
                inner.client().notify(ClientMsg::Signal {
                    to: friend.id.clone(),
                    body,
                });
            }
        }
        Ok(())
    }

    /// O último perfil que chegou desse amigo.
    pub fn friend_card(&self, id: &str) -> Card {
        self.inner
            .card_file(id)
            .map(|file| Card::load(&file))
            .unwrap_or_default()
    }

    /// Pede os perfis que faltam aos amigos online, direto de PC a PC. Espera
    /// cada resposta: chamar fora da linha da tela.
    pub fn fetch_cards(&self) {
        let inner = &self.inner;
        if !inner.direct || self.status() != Status::Online {
            return;
        }
        let mut changed = false;
        for friend in inner.client().view().friends.into_iter().filter(|f| f.online) {
            {
                let mut tries = inner.cards.lock().unwrap();
                let failures = match tries.get(&friend.id) {
                    Some(t) if t.waiting() => continue,
                    Some(t) => t.failures,
                    None => 0,
                };
                let attempt = CardTry {
                    done: false,
                    failures,
                    at: Instant::now(),
                };
                tries.insert(friend.id.clone(), attempt);
            }
            let result = self.fetch_card(&friend.id);
            changed |= matches!(result, Ok(true));
            // Se o amigo avisou de uma mudança no meio, a entrada sumiu: pede de novo.
            if let Some(attempt) = inner.cards.lock().unwrap().get_mut(&friend.id) {
                attempt.done = result.is_ok();
                attempt.failures += u32::from(result.is_err());
                attempt.at = Instant::now();
            }
        }
        if changed {
            (inner.on_change)();
        }
    }

    /// Devolve se o que está guardado mudou.
    fn fetch_card(&self, friend: &str) -> Result<bool> {
        let file = self.inner.card_file(friend)?;
        let have = fs::read(&file)
            .map(|bytes| sha256(&bytes))
            .unwrap_or_default();
        let had_path = !self.inner.no_path.lock().unwrap().contains_key(friend);
        let data = self.get_direct(friend, Want::Card { have }, MAX_CARD);
        // O perfil é um extra: se falhar, os arquivos ainda tentam o direto.
        if data.is_err() && had_path {
            self.inner.no_path.lock().unwrap().remove(friend);
        }
        let (data, _) = data?;
        if data.is_empty() {
            return Ok(false);
        }
        serde_json::from_slice::<Card>(&data)?.clean().save(&file)?;
        Ok(true)
    }
}

impl Node {
    pub fn is_shared(&self, game_id: &str, profile: &str) -> bool {
        let book = self.inner.book.lock().unwrap();
        book.shared
            .iter()
            .any(|s| s.game_id == game_id && s.profile == profile)
    }

    /// Liga ou desliga o compartilhamento. A publicação sai em `publish_changed`.
    pub fn set_shared(&self, game_id: &str, profile: &str, shared: bool) -> Result<()> {
        let mut book = self.inner.book.lock().unwrap();
        let position = book
            .shared
            .iter()
            .position(|s| s.game_id == game_id && s.profile == profile);
        match (position, shared) {
            (None, true) => book.shared.push(Shared {
                game_id: game_id.into(),
                profile: profile.into(),
                slot: hex_encode(&random_bytes::<16>()),
                ..Shared::default()
            }),
            (Some(position), false) => {
                let old = book.shared.remove(position);
                if old.generation > 0 {
                    book.removed.push(old.slot);
                }
            }
            // Ligado à mão no meio de uma party: agora é para ficar.
            (Some(position), true) => book.shared[position].temporary = false,
            (None, false) => return Ok(()),
        }
        self.inner.save(&book)
    }

    /// O perfil mudou de nome: o compartilhamento segue com ele, no mesmo lugar
    /// do servidor, para quem já acompanha não perder o vínculo.
    pub fn rename_shared(&self, game_id: &str, name: &str, to: &str) -> Result<()> {
        let mut book = self.inner.book.lock().unwrap();
        let mut entries = book.shared.iter_mut();
        let Some(entry) = entries.find(|s| s.game_id == game_id && s.profile == name) else {
            return Ok(());
        };
        entry.profile = to.into();
        self.inner.save(&book)
    }

    /// Manda ao servidor o que mudou desde a última vez. `busy` diz se o jogo
    /// está aberto: ele pode estar gravando as configurações, então vai a
    /// última versão estável. Devolve `(perfil, erro)` do que falhou.
    pub fn publish_changed(&self, busy: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
        let _one = self.inner.publishing.lock().unwrap();
        let mut errors = Vec::new();
        if self.status() != Status::Online {
            return errors;
        }
        let removed = self.inner.book.lock().unwrap().removed.clone();
        for slot in removed {
            let msg = ClientMsg::Unpublish { slot: slot.clone() };
            if self.inner.client().request(msg).is_ok() {
                let mut book = self.inner.book.lock().unwrap();
                book.removed.retain(|s| *s != slot);
                let _ = self.inner.save(&book);
            }
        }
        let shared = self.inner.book.lock().unwrap().shared.clone();
        for entry in shared {
            if let Err(error) = self.publish(&entry, busy(&entry.game_id)) {
                errors.push((entry.profile, format!("{error:#}")));
            }
        }
        errors
    }

    fn publish(&self, entry: &Shared, playing: bool) -> Result<()> {
        let Ok(profile) = Profile::open(&self.inner.data, &entry.game_id, &entry.profile) else {
            // O perfil foi apagado.
            return self.set_shared(&entry.game_id, &entry.profile, false);
        };
        let pack = if playing {
            match Pack::stable(&profile) {
                Some(pack) => pack,
                // Já há uma versão no servidor: ela continua valendo.
                None if entry.generation > 0 => return Ok(()),
                None => bail!("o modpack vai ser enviado quando você fechar o jogo"),
            }
        } else {
            let pack = Pack::from_profile(&entry.game_id, &profile)?;
            // Não guardar só atrapalha quem abrir o jogo depois.
            let _ = pack.keep(&profile);
            pack
        };
        let plain = serde_json::to_vec(&pack)?;
        if plain.len() as u64 > MAX_PACK_BYTES {
            bail!("modpack grande demais (máximo de 8 MB)");
        }
        let revision = sha256(&plain);
        let view = self.inner.client().view();
        let friends: BTreeSet<String> = view.friends.iter().map(|f| f.id.clone()).collect();
        let mine = view.mine.iter().find(|m| m.slot == entry.slot);
        let circle = Circle::load(&profile);
        let invites = circle.signature();
        let unchanged = mine.is_some_and(|m| {
            m.generation == entry.generation
                && entry.revision == revision
                && entry.circle == invites
                && entry.readers == friends
                && m.readers.iter().cloned().collect::<BTreeSet<_>>() == friends
        });
        if unchanged {
            return Ok(());
        }
        // Chave nova a cada publicação: quem saiu da lista não lê a próxima.
        let generation = entry.generation.max(mine.map_or(0, |m| m.generation)) + 1;
        let key = random_bytes::<32>();
        let me = self.id();
        let wraps = friends
            .iter()
            .map(|friend| {
                let invited = circle.members.contains(friend);
                let wrap = serde_json::to_vec(&Wrap {
                    key: hex_encode(&key),
                    generation,
                    revision: revision.clone(),
                    game_id: entry.game_id.clone(),
                    profile: entry.profile.clone(),
                    mods: pack.mods.len(),
                    community: invited,
                    files: invited && circle.files,
                    settings: invited,
                    toggles: invited,
                    applied: if invited {
                        circle.applied_for(friend)
                    } else {
                        Vec::new()
                    },
                })?;
                let context = wrap_context(me, friend, &entry.slot);
                Ok((friend.clone(), seal(&self.inner.key(friend)?, &wrap, &context)))
            })
            .collect::<Result<Vec<_>>>()?;
        self.inner.client().request(ClientMsg::Publish {
            slot: entry.slot.clone(),
            generation,
            pack: seal(&key, &plain, &pack_context(me, &entry.slot, generation)),
            wraps,
        })?;
        let mut book = self.inner.book.lock().unwrap();
        if let Some(saved) = book.shared.iter_mut().find(|s| s.slot == entry.slot) {
            saved.generation = generation;
            saved.revision = revision;
            saved.readers = friends;
            saved.circle = invites;
        }
        self.inner.save(&book)
    }

    /// Os modpacks que um amigo publicou, mesmo que ele esteja offline.
    pub fn remote_packs(&self, friend: &str) -> Result<Vec<PackInfo>> {
        Ok(self.wraps(friend)?.into_iter().map(|(info, _)| info).collect())
    }

    fn wraps(&self, friend: &str) -> Result<Vec<(PackInfo, Wrap)>> {
        if self.status() != Status::Online {
            bail!("sem conexão com o servidor");
        }
        let view = self.inner.client().view();
        let entry = view
            .friends
            .iter()
            .find(|f| f.id == friend)
            .ok_or_else(|| anyhow!("essa pessoa não está na sua lista de amigos"))?;
        let key = self.inner.key(friend)?;
        Ok(entry
            .slots
            .iter()
            .filter_map(|slot| {
                let context = wrap_context(friend, self.id(), &slot.slot);
                let bytes = open(&key, &slot.wrap, &context).ok()?;
                let wrap: Wrap = serde_json::from_slice(&bytes).ok()?;
                // O nome do jogo vira pasta: nada de caminhos.
                if !safe_id(&wrap.game_id) || wrap.generation != slot.generation {
                    return None;
                }
                let info = PackInfo {
                    slot: slot.slot.clone(),
                    game_id: wrap.game_id.clone(),
                    profile: profile_title(&wrap.profile),
                    revision: wrap.revision.clone(),
                    mods: wrap.mods,
                    community: wrap.community,
                };
                Some((info, wrap))
            })
            .collect())
    }

    /// Cria o perfil espelho. O conteúdo chega na primeira sincronização.
    pub fn follow(
        &self,
        friend: &str,
        slot: &str,
        allow_local: bool,
        from_friend: bool,
    ) -> Result<String> {
        let pack = self
            .remote_packs(friend)?
            .into_iter()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow!("esse modpack não está mais compartilhado"))?;
        let owner_name = self
            .friends()
            .into_iter()
            .find(|f| f.id == friend)
            .map(|f| f.name)
            .unwrap_or_default();
        let title = format!("{} (de {owner_name})", pack.profile);
        let profile = Profile::create_unique(&self.inner.data, &pack.game_id, &title)?;
        Follow {
            owner: friend.to_string(),
            owner_name,
            profile: pack.profile,
            slot: pack.slot,
            allow_local,
            from_friend,
            ..Follow::default()
        }
        .save(&profile)?;
        Ok(profile.name)
    }

    /// Atualiza um perfil espelho. `Ok(None)` = já estava igual ao do dono.
    pub fn sync(
        &self,
        env: &InstallEnv,
        local_profile: &str,
        asked: bool,
        index: &dyn Fn(&Pack) -> Option<Arc<Index>>,
        progress: &dyn Fn(usize, usize, &str),
    ) -> Result<Option<Report>> {
        let game_id = env.game.id.as_str();
        self.refresh_follow(game_id, local_profile)?;
        let mut profile = Profile::open(&self.inner.data, game_id, local_profile)?;
        let mut follow =
            Follow::load(&profile).ok_or_else(|| anyhow!("este perfil não segue ninguém"))?;
        if follow.on_hold(asked) {
            return Ok(None);
        }
        if follow.slot.is_empty() {
            bail!("este perfil é da versão antiga; pare de seguir e siga de novo");
        }
        let (info, wrap) = self
            .wraps(&follow.owner)?
            .into_iter()
            .find(|(p, _)| p.slot == follow.slot && p.game_id == game_id)
            .ok_or_else(|| anyhow!("{} parou de compartilhar este modpack", follow.owner_name))?;
        if wrap.generation < follow.generation {
            bail!("o servidor mandou uma versão antiga deste modpack; ela foi ignorada");
        }
        if info.revision == follow.revision {
            return Ok(None);
        }
        // Faltando arquivo, só tenta de novo quando mudar algo ou de tempos em
        // tempos: cada tentativa baixa o modpack inteiro.
        let name = format!("{game_id}/{local_profile}");
        let owner_online = self.inner.client().friend_online(&follow.owner);
        let waiting = self.inner.pending.lock().unwrap().get(&name).is_some_and(|p| {
            p.revision == info.revision
                && p.owner_online == owner_online
                && (!owner_online || p.at.elapsed() < RETRY_PENDING)
        });
        if waiting {
            return Ok(None);
        }
        let mut pack = self.fetch_pack(&follow.owner, &follow.slot, &wrap)?;
        rules::overlay(&mut pack, &follow.pending);
        let index = index(&pack);
        let (owner, slot) = (follow.owner.clone(), follow.slot.clone());
        let friend = |full_name: &str| self.fetch_file(&owner, &slot, full_name);
        follow.generation = wrap.generation;
        let report = sync::apply(
            env,
            index.as_deref(),
            &mut profile,
            &pack,
            &mut follow,
            &friend,
            progress,
        )?;
        if report.pending.is_empty() {
            // Com pedidos pendentes o perfil difere do do dono; o que vale para
            // saber se ele mudou é a revisão dele.
            follow.revision = info.revision.clone();
            follow.save(&profile)?;
        }
        let mut pending = self.inner.pending.lock().unwrap();
        if report.pending.is_empty() {
            pending.remove(&name);
        } else {
            let state = Pending {
                revision: info.revision,
                owner_online,
                at: Instant::now(),
            };
            pending.insert(name, state);
        }
        Ok(Some(report))
    }

    /// Os mods de um modpack de amigo, para olhar antes de seguir.
    pub fn pack_mods(&self, friend: &str, slot: &str) -> Result<Vec<PackMod>> {
        let (_, wrap) = self
            .wraps(friend)?
            .into_iter()
            .find(|(p, _)| p.slot == slot)
            .ok_or_else(|| anyhow!("esse modpack não está mais compartilhado"))?;
        Ok(self.fetch_pack(friend, slot, &wrap)?.mods)
    }

    fn fetch_pack(&self, owner: &str, slot: &str, wrap: &Wrap) -> Result<Pack> {
        let Reply::Pack { generation, pack } = self.inner.client().request(ClientMsg::Fetch {
            owner: owner.to_string(),
            slot: slot.to_string(),
        })?
        else {
            bail!("resposta inesperada");
        };
        if generation != wrap.generation {
            bail!("o modpack mudou agora há pouco; tente de novo");
        }
        let key = key_from_hex(&wrap.key)?;
        let plain = open(&key, &pack, &pack_context(owner, slot, generation))?;
        if sha256(&plain) != wrap.revision {
            bail!("o modpack chegou diferente do anunciado");
        }
        Ok(serde_json::from_slice(&plain)?)
    }

    /// Esquece a espera: a próxima `sync` tenta tudo de novo.
    pub fn retry_pending(&self, game_id: &str, local_profile: &str) {
        let key = format!("{game_id}/{local_profile}");
        self.inner.pending.lock().unwrap().remove(&key);
    }

    /// Um arquivo que o dono pode mandar. `Ok(None)` = não deu para pegar agora.
    fn fetch_file(&self, owner: &str, slot: &str, full_name: &str) -> Result<Option<Vec<u8>>> {
        let want = Want::File {
            slot: slot.into(),
            full_name: full_name.into(),
        };
        Ok(self.fetch(owner, want).ok())
    }

    /// Um arquivo de um amigo: direto e, sem caminho, pelo servidor.
    fn fetch(&self, friend: &str, want: Want) -> Result<Vec<u8>> {
        let failed = self.inner.no_path.lock().unwrap().get(friend).copied();
        if self.inner.direct && failed.is_none_or(|at| at.elapsed() > NO_PATH_FOR) {
            if let Ok((data, _)) = self.get_direct(friend, want.clone(), MAX_FILE) {
                return Ok(data);
            }
        }
        Ok(self.get_relay(friend, want, MAX_FILE)?.0)
    }

    /// Mede a ligação com um amigo, mandando `size` bytes dele para cá (no
    /// máximo 2 MB se for pelo servidor).
    pub fn probe(&self, friend: &str, size: u64) -> Result<Probe> {
        let mut started = Instant::now();
        let want = Want::Probe { size };
        let mut via = "direct";
        let (data, connect) = match self.get_direct(friend, want.clone(), MAX_PROBE) {
            Ok(result) => result,
            Err(_) => {
                via = "server";
                started = Instant::now();
                self.get_relay(friend, want, MAX_RELAY_PROBE)?
            }
        };
        let transfer = started.elapsed().saturating_sub(connect).as_secs_f64();
        Ok(Probe {
            via,
            connect_ms: connect.as_millis(),
            bytes: data.len() as u64,
            megabytes_per_second: data.len() as f64 / 1e6 / transfer.max(0.001),
        })
    }

    /// Um número para o pedido e a fila onde as respostas chegam.
    fn expect(&self, friend: &str) -> (u32, Receiver<Incoming>) {
        let transfer = u32::from_le_bytes(random_bytes::<4>());
        let (sender, answers) = mpsc::channel();
        self.inner
            .waiting
            .lock()
            .unwrap()
            .insert(transfer, (friend.to_string(), sender));
        (transfer, answers)
    }

    /// Pede algo pela passagem do servidor. Devolve os dados e quanto levou
    /// para o primeiro pedaço chegar.
    fn get_relay(&self, friend: &str, want: Want, max: u64) -> Result<(Vec<u8>, Duration)> {
        let inner = &self.inner;
        if !inner.client().friend_online(friend) {
            bail!("o amigo está offline");
        }
        let started = Instant::now();
        let (transfer, answers) = self.expect(friend);
        let run = || {
            let ask = Body::Relay { transfer, want };
            inner.client().request(ClientMsg::Signal {
                to: friend.to_string(),
                body: inner.seal_body(friend, &ask)?,
            })?;
            let mut data = Vec::new();
            let mut connect = Duration::ZERO;
            let mut expected = 0u32;
            let mut heard = Instant::now();
            loop {
                match answers.recv_timeout(Duration::from_millis(200)) {
                    Ok(Incoming::Chunk {
                        index,
                        last,
                        data: part,
                    }) if index == expected => {
                        if index == 0 {
                            connect = started.elapsed();
                        }
                        if (data.len() + part.len()) as u64 > max {
                            bail!("o arquivo é grande demais");
                        }
                        data.extend_from_slice(&part);
                        expected += 1;
                        heard = Instant::now();
                        if last || expected.is_multiple_of(ACK_EVERY) {
                            let ack = [transfer.to_be_bytes(), expected.to_be_bytes()].concat();
                            inner.send_frame(friend, ACK_FRAME, &ack)?;
                        }
                        if last {
                            return Ok((data, connect));
                        }
                    }
                    Ok(Incoming::Signal(Body::Refuse { reason, .. })) => bail!("{reason}"),
                    Ok(_) => {}
                    Err(RecvTimeoutError::Disconnected) => bail!("a passagem foi interrompida"),
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if !inner.client().friend_online(friend) {
                    bail!("o amigo saiu no meio");
                }
                if heard.elapsed() > STALL {
                    bail!("o amigo parou de mandar");
                }
            }
        };
        let result = run();
        inner.waiting.lock().unwrap().remove(&transfer);
        result
    }

    /// Pede algo direto ao PC do amigo. Devolve os dados e quanto levou para a
    /// conexão abrir.
    fn get_direct(&self, friend: &str, want: Want, max: u64) -> Result<(Vec<u8>, Duration)> {
        let inner = &self.inner;
        if !inner.direct {
            bail!("a ligação direta está desligada");
        }
        if !inner.client().friend_online(friend) {
            bail!("o amigo está offline");
        }
        let started = Instant::now();
        let endpoint = Endpoint::open(&inner.stun)?;
        let token = hex_encode(&random_bytes::<16>());
        let (transfer, answers) = self.expect(friend);
        let run = || {
            let offer = Body::Offer {
                transfer,
                token: token.clone(),
                candidates: endpoint.candidates.clone(),
                want,
            };
            inner.client().request(ClientMsg::Signal {
                to: friend.to_string(),
                body: inner.seal_body(friend, &offer)?,
            })?;
            let deadline = started + GIVE_UP;
            let left = deadline.saturating_duration_since(Instant::now());
            let no_path = || {
                let mut failed = inner.no_path.lock().unwrap();
                failed.insert(friend.to_string(), Instant::now());
            };
            let peers = match answers.recv_timeout(left) {
                Ok(Incoming::Signal(Body::Answer { candidates, .. })) => candidates,
                Ok(Incoming::Signal(Body::Refuse { reason, .. })) => bail!("{reason}"),
                _ => {
                    no_path();
                    bail!("o amigo não respondeu");
                }
            };
            let received = endpoint.punch(&token, &peers, deadline).and_then(|peer| {
                endpoint.receive(&token, peer, &inner.identity, friend, max, started)
            });
            match received {
                Ok(_) => {
                    inner.no_path.lock().unwrap().remove(friend);
                }
                Err(_) => no_path(),
            }
            received
        };
        let result = run();
        inner.waiting.lock().unwrap().remove(&transfer);
        result
    }
}

fn pack_context(owner: &str, slot: &str, generation: u64) -> String {
    format!("{}|{generation}", context("pack", owner, slot))
}

fn wrap_context(owner: &str, reader: &str, slot: &str) -> String {
    format!("{}|{slot}", context("wrap", owner, reader))
}

impl Inner {
    fn client(&self) -> &Client {
        self.client.get().expect("o cliente é criado no início")
    }

    fn key(&self, friend: &str) -> Result<[u8; 32]> {
        Ok(pair_key(&self.secret, friend)?)
    }

    fn my_card(&self) -> Card {
        Card::load(&self.data.join(MY_CARD))
    }

    fn card_file(&self, friend: &str) -> Result<PathBuf> {
        // O id vira nome de arquivo: só o formato certo passa.
        key_from_hex(friend)?;
        Ok(self.data.join(CARDS).join(format!("{friend}.json")))
    }

    /// Esquece o perfil de quem não é mais amigo.
    fn drop_cards(&self, friends: &[String]) {
        let Ok(files) = fs::read_dir(self.data.join(CARDS)) else {
            return;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let id = name.split('.').next().unwrap_or_default();
            if !friends.iter().any(|f| f == id) {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    fn sealed_name(&self, friend: &str) -> Result<String> {
        let name = self.name.lock().unwrap().clone();
        let context = context("name", &self.identity.id, friend);
        Ok(seal(&self.key(friend)?, name.as_bytes(), &context))
    }

    fn open_name(&self, friend: &str, sealed: &str) -> String {
        self.key(friend)
            .ok()
            .and_then(|key| open(&key, sealed, &context("name", friend, &self.identity.id)).ok())
            .map(|bytes| clean_name(&String::from_utf8_lossy(&bytes)))
            .unwrap_or_else(|| "Sem nome".into())
    }

    fn save(&self, book: &Book) -> Result<()> {
        let temporary = self.data.join("friends.json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(book)?)?;
        fs::rename(temporary, self.data.join("friends.json"))?;
        Ok(())
    }

    fn seal_body(&self, friend: &str, body: &Body) -> Result<String> {
        let context = context("signal", &self.identity.id, friend);
        Ok(seal(&self.key(friend)?, &serde_json::to_vec(body)?, &context))
    }

    /// Um sinal de um amigo. Chamado na linha do servidor: não pode esperar.
    fn signal(self: &Arc<Self>, from: String, sealed: &str) {
        let Ok(key) = self.key(&from) else { return };
        let context = context("signal", &from, &self.identity.id);
        let Some(body) = open(&key, sealed, &context)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Body>(&bytes).ok())
        else {
            return;
        };
        match body {
            Body::Offer {
                transfer,
                token,
                candidates,
                want,
            } => {
                if !self.direct {
                    return self.refuse(&from, transfer, "o amigo não aceita ligação direta");
                }
                self.serve(from, transfer, move |inner, friend| {
                    inner.offer(friend, transfer, &token, &candidates, &want)
                });
            }
            Body::Relay { transfer, want } => self.serve(from, transfer, move |inner, friend| {
                inner.relay(friend, transfer, &want)
            }),
            Body::Changed {} => {
                self.cards.lock().unwrap().remove(&from);
            }
            Body::PartyInvite { .. }
            | Body::PartyStep { .. }
            | Body::PartyState { .. }
            | Body::PartyMods { .. }
            | Body::PartyModsCleared { .. }
            | Body::PartyEnd { .. } => self.party_signal(&from, body),
            Body::Answer { transfer, .. } | Body::Refuse { transfer, .. } => {
                self.deliver(&from, transfer, Incoming::Signal(body));
            }
            Body::Activity { playing } => self.saw(from, playing),
        }
    }

    /// Guarda o que um amigo disse que está jogando.
    fn saw(&self, from: String, playing: Option<Activity>) {
        let playing = playing.map(|a| Activity {
            game_id: a.game_id.chars().take(64).collect(),
            profile: profile_title(&a.profile),
            mods: a.mods.min(1000),
        });
        let changed = {
            let mut seen = self.seen.lock().unwrap();
            match playing {
                Some(new) => seen.insert(from, new.clone()) != Some(new),
                None => seen.remove(&from).is_some(),
            }
        };
        if changed {
            (self.on_change)();
        }
    }

    /// Atende um pedido numa linha própria, com limite de quantos ao mesmo tempo.
    fn serve(
        self: &Arc<Self>,
        friend: String,
        transfer: u32,
        work: impl FnOnce(&Inner, &str) -> Result<()> + Send + 'static,
    ) {
        // Invisível não entrega nada, nem diz que está aqui.
        if !self.visible.load(Ordering::SeqCst) {
            return;
        }
        if !self.client().view().friends.iter().any(|f| f.id == friend) {
            return;
        }
        if self.serving.fetch_add(1, Ordering::SeqCst) >= MAX_SERVING {
            self.serving.fetch_sub(1, Ordering::SeqCst);
            return self.refuse(&friend, transfer, "o amigo está ocupado");
        }
        let inner = self.clone();
        thread::spawn(move || {
            // Uma falha no meio: quem pediu percebe pelo prazo.
            let _ = work(&inner, &friend);
            inner.serving.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn deliver(&self, from: &str, transfer: u32, incoming: Incoming) {
        if let Some((friend, waiting)) = self.waiting.lock().unwrap().get(&transfer) {
            if friend == from {
                let _ = waiting.send(incoming);
            }
        }
    }

    /// `[32 bytes destino][tipo][cifrado]`, pela passagem do servidor.
    fn send_frame(&self, friend: &str, kind: u8, plain: &[u8]) -> Result<()> {
        let label = if kind == ACK_FRAME { "ack" } else { "chunk" };
        let context = context(label, &self.identity.id, friend);
        let mut frame = key_from_hex(friend)?.to_vec();
        frame.push(kind);
        frame.extend(seal_bytes(&self.key(friend)?, plain, &context));
        if !self.client().binary(frame) {
            bail!("sem conexão com o servidor");
        }
        Ok(())
    }

    /// Um quadro vindo da passagem: `[32 bytes origem][tipo][cifrado]`.
    fn frame(&self, data: &[u8]) {
        if data.len() < 33 {
            return;
        }
        let from = hex_encode(&data[..32]);
        let kind = data[32];
        let label = if kind == ACK_FRAME { "ack" } else { "chunk" };
        let context = context(label, &from, &self.identity.id);
        let Some(plain) = self
            .key(&from)
            .ok()
            .and_then(|key| open_bytes(&key, &data[33..], &context).ok())
        else {
            return;
        };
        let number = |at: usize| {
            plain
                .get(at..at + 4)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_be_bytes)
        };
        let (Some(transfer), Some(position)) = (number(0), number(4)) else {
            return;
        };
        match kind {
            ACK_FRAME => {
                if let Some(acks) = self.sending.lock().unwrap().get(&(from, transfer)) {
                    let _ = acks.send(position);
                }
            }
            CHUNK_FRAME if plain.len() >= 9 => self.deliver(
                &from,
                transfer,
                Incoming::Chunk {
                    index: position,
                    last: plain[8] != 0,
                    data: plain[9..].to_vec(),
                },
            ),
            _ => {}
        }
    }

    /// Manda pelo servidor, parando se o amigo sair, deixar de ser amigo ou
    /// parar de confirmar.
    fn relay(&self, friend: &str, transfer: u32, want: &Want) -> Result<()> {
        let data = match self.wanted(friend, want, true) {
            Ok(data) => data,
            Err(error) => {
                self.refuse(friend, transfer, &error.to_string());
                return Err(error);
            }
        };
        let (sender, acks) = mpsc::channel();
        let key = (friend.to_string(), transfer);
        self.sending.lock().unwrap().insert(key.clone(), sender);
        let run = || -> Result<()> {
            let total = data.len().div_ceil(CHUNK).max(1) as u32;
            let mut confirmed = 0u32;
            for index in 0..total {
                while index >= confirmed + WINDOW {
                    confirmed = confirmed.max(acks.recv_timeout(STALL)?);
                }
                if !self.visible.load(Ordering::SeqCst) || !self.client().friend_online(friend) {
                    bail!("o amigo saiu no meio");
                }
                let start = index as usize * CHUNK;
                let part = &data[start..data.len().min(start + CHUNK)];
                let mut plain = [transfer.to_be_bytes(), index.to_be_bytes()].concat();
                plain.push(u8::from(index + 1 == total));
                plain.extend_from_slice(part);
                self.send_frame(friend, CHUNK_FRAME, &plain)?;
            }
            Ok(())
        };
        let result = run();
        self.sending.lock().unwrap().remove(&key);
        result
    }

    fn refuse(&self, friend: &str, transfer: u32, reason: &str) {
        let refuse = Body::Refuse {
            transfer,
            reason: reason.to_string(),
        };
        if let Ok(body) = self.seal_body(friend, &refuse) {
            self.client().notify(ClientMsg::Signal {
                to: friend.to_string(),
                body,
            });
        }
    }

    fn offer(
        &self,
        friend: &str,
        transfer: u32,
        token: &str,
        peers: &[std::net::SocketAddr],
        want: &Want,
    ) -> Result<()> {
        let data = match self.wanted(friend, want, false) {
            Ok(data) => data,
            Err(error) => {
                self.refuse(friend, transfer, &error.to_string());
                return Err(error);
            }
        };
        let endpoint = Endpoint::open(&self.stun)?;
        let answer = Body::Answer {
            transfer,
            candidates: endpoint.candidates.clone(),
        };
        self.client().notify(ClientMsg::Signal {
            to: friend.to_string(),
            body: self.seal_body(friend, &answer)?,
        });
        endpoint.punch(token, peers, Instant::now() + GIVE_UP)?;
        endpoint.serve(token, &self.identity, friend, &data)
    }

    /// Os dados pedidos. Só sai arquivo de modpack que está compartilhado, ou,
    /// para o dono dele, o de um pedido meu; pelo servidor, só o que não está na
    /// Thunderstore.
    fn wanted(&self, friend: &str, want: &Want, relay: bool) -> Result<Vec<u8>> {
        match want {
            Want::Offered {
                game_id,
                slot,
                full_name,
            } => self.offered(friend, game_id, slot, full_name),
            Want::Card { have } => {
                if relay {
                    bail!("o perfil só vai direto de um PC ao outro");
                }
                let mut card = self.my_card();
                card.app = env!("CARGO_PKG_VERSION").into();
                let card = serde_json::to_vec(&card)?;
                Ok(if sha256(&card) == *have { Vec::new() } else { card })
            }
            Want::Probe { size } => {
                let max = if relay { MAX_RELAY_PROBE } else { MAX_PROBE };
                Ok(vec![0; (*size).min(max) as usize])
            }
            Want::File { slot, full_name } => {
                let not_shared = || anyhow!("o amigo não compartilha mais esse arquivo");
                let shared = self
                    .book
                    .lock()
                    .unwrap()
                    .shared
                    .iter()
                    .find(|s| s.slot == *slot)
                    .cloned()
                    .ok_or_else(not_shared)?;
                let profile = Profile::open(&self.data, &shared.game_id, &shared.profile)?;
                let wanted = profile.find(full_name).ok_or_else(not_shared)?;
                let file = if wanted.local {
                    let name = format!("{}.zip", wanted.full_name);
                    profile.dir.join(LOCAL_DIR).join(name)
                } else if relay {
                    bail!("esse mod vem da Thunderstore");
                } else {
                    let name = format!("{}-{}.zip", wanted.full_name, wanted.version);
                    self.data.join("cache").join(name)
                };
                if fs::metadata(&file)?.len() > MAX_FILE {
                    bail!("o arquivo passa de 200 MB");
                }
                if wanted.local {
                    manager::local_zip(&profile, full_name)
                } else {
                    Ok(fs::read(file)?)
                }
            }
        }
    }

    /// O `.zip` que pedi para pôr no modpack de `owner`: só sai para essa
    /// pessoa, e só enquanto o pedido espera.
    fn offered(&self, owner: &str, game_id: &str, slot: &str, full_name: &str) -> Result<Vec<u8>> {
        let asked = |c: &crate::community::Change| {
            c.add.iter().any(|m| m.local && m.full_name == full_name)
        };
        if safe_id(game_id) {
            for name in crate::profile::list(&self.data, game_id) {
                let Ok(profile) = Profile::open(&self.data, game_id, &name) else {
                    continue;
                };
                let mine = Follow::load(&profile).is_some_and(|f| {
                    f.owner == owner && f.slot == slot && f.pending.iter().any(asked)
                });
                if mine {
                    return manager::local_zip(&profile, full_name);
                }
            }
        }
        bail!("{}", crate::community::GONE)
    }

    /// Conta aos amigos o nome novo, uma vez por mudança.
    fn announce(&self) {
        // Também é chamado de dentro da linha do servidor: não pode esperar.
        if self.client().status() != Status::Online {
            return;
        }
        let name = self.name.lock().unwrap().clone();
        let mut book = self.book.lock().unwrap();
        if book.announced == name {
            return;
        }
        let names: Vec<(String, String)> = self
            .client()
            .view()
            .friends
            .iter()
            .filter_map(|f| Some((f.id.clone(), self.sealed_name(&f.id).ok()?)))
            .collect();
        if !names.is_empty() {
            self.client().notify(ClientMsg::Names { names });
        }
        book.announced = name;
        let _ = self.save(&book);
    }

    fn event(self: &Arc<Self>, event: Event) {
        // A primeira visão chega antes de `client` existir por um instante.
        if self.client.get().is_none() {
            return;
        }
        match event {
            Event::View => {
                let friends = self.client().view().friends;
                // Quem saiu é pedido de novo quando voltar.
                self.cards
                    .lock()
                    .unwrap()
                    .retain(|id, _| friends.iter().any(|f| f.id == *id && f.online));
                self.party_presence(&friends);
                let ids: Vec<String> = friends.iter().map(|f| f.id.clone()).collect();
                self.drop_cards(&ids);
                let known: Vec<Known> = friends
                    .iter()
                    .map(|f| Known {
                        id: f.id.clone(),
                        name: self.open_name(&f.id, &f.name),
                    })
                    .collect();
                {
                    let mut book = self.book.lock().unwrap();
                    if book.known != known {
                        book.known = known;
                        let _ = self.save(&book);
                    }
                }
                (self.on_change)();
            }
            Event::Status => {
                if self.client().status() != Status::Online {
                    self.party_reconnect();
                }
                self.announce();
                (self.on_change)();
            }
            Event::Signal { from, body } => self.signal(from, &body),
            Event::Binary(data) => self.frame(&data),
            Event::Mail(letters) => self.mail(letters),
        }
    }
}

/// Um identificador que veio de outro PC: letras, números, traço e sublinhado.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Nome de perfil vindo de outro PC, com o mesmo limite de quando o app cria um.
fn profile_title(name: &str) -> String {
    crate::paths::clean_profile_name(name).unwrap_or_else(|| "Sem nome".into())
}

fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if name.trim().is_empty() {
        "Sem nome".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Só o anfitrião manda na party, e convite só de amigo.
    #[test]
    fn party_ignora_quem_nao_e_o_anfitriao() {
        use crate::party::{Party, Step};
        let tmp = tempfile::tempdir().unwrap();
        let config = Config {
            data: tmp.path().into(),
            name: "a".into(),
            server: String::new(),
            stun: Vec::new(),
            direct: false,
        };
        let node = Node::start(config, || {}).unwrap();
        let (host, other) = ("aa".repeat(32), "bb".repeat(32));
        node.inner.party.lock().unwrap().current = Some(Party {
            id: "p1".into(),
            hosting: false,
            host: host.clone(),
            host_name: "h".into(),
            game_id: "REPO".into(),
            profile: "Turma".into(),
            slot: "cc".into(),
            temporary: true,
            host_steam: 1,
            started: false,
            code: String::new(),
            members: Vec::new(),
            step: Step::Ready,
            mods: None,
        });
        let state = |id: &str| Body::PartyState {
            party: id.into(),
            started: true,
            code: "X".into(),
            members: Vec::new(),
        };
        let end = Body::PartyEnd { party: "p1".into() };
        node.inner.party_signal(&other, state("p1"));
        node.inner.party_signal(&host, state("outra"));
        node.inner.party_signal(&other, end.clone());
        let current = node.party().unwrap();
        assert!(!current.started && current.code.is_empty());

        node.inner.party_signal(&other, Body::PartyInvite {
            party: "p2".into(),
            game_id: "REPO".into(),
            profile: "Turma".into(),
            slot: "dd".into(),
            temporary: true,
            host_steam: 2,
        });
        assert!(node.party_invites().is_empty(), "quem não é amigo não chama");

        node.inner.party_signal(&host, state("p1"));
        assert!(node.party().unwrap().started);
        node.inner.party_signal(&host, end);
        assert!(node.party().is_none());
    }

    #[test]
    fn perfil_nao_sai_pela_passagem_do_servidor() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config {
            data: tmp.path().into(),
            name: "a".into(),
            server: String::new(),
            stun: Vec::new(),
            direct: true,
        };
        let node = Node::start(config, || {}).unwrap();
        let want = Want::Card { have: String::new() };
        assert!(node.inner.wanted("x", &want, true).is_err());
        let sent = node.inner.wanted("x", &want, false).unwrap();
        let expected = Card {
            app: env!("CARGO_PKG_VERSION").into(),
            ..Card::default()
        };
        assert_eq!(serde_json::from_slice::<Card>(&sent).unwrap(), expected);
        let same = Want::Card { have: sha256(&sent) };
        assert!(
            node.inner.wanted("x", &same, false).unwrap().is_empty(),
            "quem já tem não recebe de novo"
        );
    }
}
