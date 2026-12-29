//! Regras do servidor: amizades, presença, modpacks cifrados e repasse.
//!
//! Não guarda nada em memória: as conexões chegam em `Ctx::sessions` e o resto
//! está no `Store`. Assim o Durable Object pode hibernar entre mensagens.

#[cfg(feature = "native")]
pub mod native;
mod store;

pub use store::{MemoryStore, Store};

use modlink_proto::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Uma chave mais curta que isto não protege nada.
const MIN_KEY: usize = 16;

/// O que um pedido ao servidor quer, depois de conferida a chave de convite.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Connect,
    /// Baixar o instalador dos amigos.
    Download,
    /// Chave errada ou faltando.
    Denied,
    /// O dono ainda não criou a chave: fechado para todos.
    Unconfigured,
    NotFound,
}

/// `/ws/<chave>` conecta e `/baixar/<chave>` baixa o instalador.
pub fn route(path: &str, key: Option<&str>) -> Route {
    let path = path.strip_prefix('/').unwrap_or(path);
    let (action, given) = path.split_once('/').unwrap_or((path, ""));
    let wanted = match action {
        "ws" => Route::Connect,
        "baixar" => Route::Download,
        _ => return Route::NotFound,
    };
    let Some(key) = key.map(str::trim).filter(|k| k.len() >= MIN_KEY) else {
        return Route::Unconfigured;
    };
    // Compara tudo sempre, para o tempo de resposta não revelar a chave.
    let differs = given
        .bytes()
        .zip(key.bytes())
        .fold(given.len() ^ key.len(), |d, (a, b)| d | usize::from(a ^ b));
    if differs == 0 {
        wanted
    } else {
        Route::Denied
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub conn: u32,
    /// Preenchido depois de provar a chave.
    pub id: Option<String>,
    pending: Option<Pending>,
    pub seen_ms: u64,
    pub visible: bool,
    /// Quem esta conexão chamou: pode responder mesmo com ela invisível.
    #[serde(default)]
    asked: Vec<String>,
    window_ms: u64,
    count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    id: String,
    server_secret: String,
    nonce: String,
}

impl Session {
    pub fn new(conn: u32, now_ms: u64) -> Session {
        Session {
            conn,
            id: None,
            pending: None,
            seen_ms: now_ms,
            visible: true,
            asked: Vec::new(),
            window_ms: now_ms,
            count: 0,
        }
    }
}

pub struct Ctx<'a> {
    pub store: &'a mut dyn Store,
    pub sessions: &'a mut Vec<Session>,
    pub now_ms: u64,
    pub random: &'a mut dyn FnMut(&mut [u8]),
    /// Chave do Klipy, entregue a quem entrou. Vazia = sem GIF.
    pub klipy: &'a str,
}

pub enum Input<'a> {
    Text(&'a str),
    Binary(&'a [u8]),
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Text(u32, String),
    Binary(u32, Vec<u8>),
    Close(u32, u16, &'static str),
    /// Acordar neste momento (ms) para apagar mensagens vencidas.
    Alarm(u64),
}

/// Pedaço de modpack por linha: bem abaixo dos 8 MB do SQLite da Cloudflare.
const PART: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Slot {
    generation: u64,
    parts: usize,
}

/// Uma mensagem esperando o destinatário: `mail:<para>:<de>:<id>`.
#[derive(Serialize, Deserialize)]
struct Held {
    at: u64,
    body: String,
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Trata o que chegou de uma conexão e diz o que enviar.
pub fn handle(ctx: &mut Ctx, conn: u32, input: Input) -> Vec<Output> {
    let mut hub = Hub {
        ctx,
        out: Vec::new(),
        dirty: BTreeSet::new(),
        deliver: false,
    };
    let reply = match input {
        Input::Closed => {
            hub.drop_session(conn);
            None
        }
        Input::Binary(frame) => {
            hub.relay(conn, frame);
            None
        }
        Input::Text(text) => hub.text(conn, text),
    };
    hub.sweep(conn);
    // As visões saem antes da resposta: quem pediu já recebe o estado novo.
    hub.push_views();
    if let Some((seq, reply)) = reply {
        hub.send(conn, &ServerMsg::Reply { seq, reply });
    }
    // Depois da resposta: quem acabou de entrar já pode confirmar o que receber.
    if hub.deliver {
        hub.deliver_mail(conn);
    }
    hub.out
}

struct Hub<'a, 'b> {
    ctx: &'a mut Ctx<'b>,
    out: Vec<Output>,
    /// Quem precisa receber a visão de novo.
    dirty: BTreeSet<String>,
    /// Entregar mensagens a quem falou, depois da resposta.
    deliver: bool,
}

type Answer = Result<Reply, String>;

impl Hub<'_, '_> {
    fn session(&mut self, conn: u32) -> Option<&mut Session> {
        self.ctx.sessions.iter_mut().find(|s| s.conn == conn)
    }

    fn send(&mut self, conn: u32, message: &ServerMsg) {
        if let Ok(text) = serde_json::to_string(message) {
            self.out.push(Output::Text(conn, text));
        }
    }

    fn close(&mut self, conn: u32, code: u16, reason: &'static str) {
        self.out.push(Output::Close(conn, code, reason));
        self.drop_session(conn);
    }

    fn drop_session(&mut self, conn: u32) {
        let Some(position) = self.ctx.sessions.iter().position(|s| s.conn == conn) else {
            return;
        };
        if let Some(id) = self.ctx.sessions.remove(position).id {
            self.presence_changed(&id);
        }
    }

    fn presence_changed(&mut self, id: &str) {
        let friends = self.ids(&format!("friend:{id}:"));
        self.dirty.extend(friends);
    }

    /// Os finais das chaves que começam com `prefix`.
    fn ids(&self, prefix: &str) -> Vec<String> {
        self.ctx
            .store
            .list(prefix)
            .into_iter()
            .map(|(key, _)| key[prefix.len()..].to_string())
            .collect()
    }

    fn exists(&self, key: &str) -> bool {
        self.ctx.store.get(key).is_some()
    }

    fn online(&self, id: &str) -> Option<u32> {
        self.ctx
            .sessions
            .iter()
            .find(|s| s.visible && s.id.as_deref() == Some(id))
            .map(|s| s.conn)
    }

    /// Onde entregar algo de `from` para `to`: invisível só recebe de quem ele
    /// mesmo chamou.
    fn reachable(&self, to: &str, from: &str) -> Option<u32> {
        self.ctx
            .sessions
            .iter()
            .find(|s| {
                s.id.as_deref() == Some(to) && (s.visible || s.asked.iter().any(|id| id == from))
            })
            .map(|s| s.conn)
    }

    fn text(&mut self, conn: u32, text: &str) -> Option<(u32, Reply)> {
        let now = self.ctx.now_ms;
        let session = self.session(conn)?;
        session.seen_ms = now;
        if now.saturating_sub(session.window_ms) >= 60_000 {
            session.window_ms = now;
            session.count = 0;
        }
        session.count += 1;
        if session.count > MAX_PER_MINUTE {
            self.close(conn, CLOSE_FLOOD, "mensagens demais");
            return None;
        }
        let me = session.id.clone();
        let Ok(Envelope { seq, msg }) = serde_json::from_str::<Envelope>(text) else {
            self.close(conn, CLOSE_PROTOCOL, "mensagem inválida");
            return None;
        };
        let answer = match (me, msg) {
            (None, ClientMsg::Hello { id }) => self.hello(conn, id),
            (None, ClientMsg::Auth { proof }) => self.auth(conn, &proof),
            (Some(_), ClientMsg::Hello { .. } | ClientMsg::Auth { .. }) => None,
            (Some(me), msg) => Some(self.command(conn, &me, msg)),
            (None, _) => None,
        };
        match answer {
            Some(answer) => Some((
                seq,
                answer.unwrap_or_else(|message| Reply::Error { message }),
            )),
            None => {
                self.close(conn, CLOSE_PROTOCOL, "fora de ordem");
                None
            }
        }
    }

    /// `None` = quebrou o protocolo.
    fn hello(&mut self, conn: u32, id: String) -> Option<Answer> {
        key_from_hex(&id).ok()?;
        let mut server_secret = [0u8; 32];
        let mut nonce = [0u8; 16];
        (self.ctx.random)(&mut server_secret);
        (self.ctx.random)(&mut nonce);
        let nonce = hex_encode(&nonce);
        let server_key = public_id(&Secret(server_secret));
        self.session(conn)?.pending = Some(Pending {
            id: id.to_ascii_lowercase(),
            server_secret: hex_encode(&server_secret),
            nonce: nonce.clone(),
        });
        Some(Ok(Reply::Challenge { server_key, nonce }))
    }

    fn auth(&mut self, conn: u32, proof: &str) -> Option<Answer> {
        let pending = self.session(conn)?.pending.take()?;
        let server_secret = Secret(key_from_hex(&pending.server_secret).ok()?);
        if !verify(&server_secret, &pending.id, &pending.nonce, proof) {
            return None;
        }
        let id = pending.id;
        // A mesma identidade em outro lugar: fica a conexão nova.
        let older: Vec<u32> = self
            .ctx
            .sessions
            .iter()
            .filter(|s| s.conn != conn && s.id.as_ref() == Some(&id))
            .map(|s| s.conn)
            .collect();
        for other in older {
            self.close(other, CLOSE_REPLACED, "conectado em outro PC");
        }
        self.session(conn)?.id = Some(id.clone());
        self.presence_changed(&id);
        self.dirty.insert(id.clone());
        self.deliver = true;
        if !self.exists(&format!("dev:{id}")) {
            let code = code_of(&id).ok()?;
            let saved = self
                .ctx
                .store
                .put(&format!("code:{code}"), &id)
                .and_then(|()| self.ctx.store.put(&format!("dev:{id}"), "1"));
            if let Err(message) = saved {
                return Some(Err(message));
            }
        }
        Some(Ok(Reply::Ok))
    }

    fn command(&mut self, conn: u32, me: &str, msg: ClientMsg) -> Answer {
        match msg {
            ClientMsg::Lookup { code } => normalize_code(&code)
                .and_then(|code| self.ctx.store.get(&format!("code:{code}")))
                .map(|id| Reply::Found { id })
                .ok_or_else(|| {
                    "não achei ninguém com esse código; a pessoa precisa ter aberto o app".into()
                }),
            ClientMsg::Invite { to, name } => self.invite(me, &to, &name),
            ClientMsg::Answer { from, accept, name } => self.answer(me, &from, accept, &name),
            ClientMsg::Remove { friend } => self.remove(me, &friend),
            ClientMsg::Names { names } => self.names(me, names),
            ClientMsg::Publish {
                slot,
                generation,
                pack,
                wraps,
            } => self.publish(me, &slot, generation, &pack, wraps),
            ClientMsg::Unpublish { slot } => self.unpublish(me, &slot),
            ClientMsg::Fetch { owner, slot } => self.fetch(me, &owner, &slot),
            ClientMsg::Signal { to, body } => self.signal(me, &to, body),
            ClientMsg::Visible { visible } => {
                if let Some(session) = self.session(conn) {
                    session.visible = visible;
                }
                self.presence_changed(me);
                Ok(Reply::Ok)
            }
            ClientMsg::Alive => Ok(Reply::Ok),
            ClientMsg::Post { to, id, body } => self.post(me, &to, &id, body),
            ClientMsg::Got { letters } => self.got(me, letters),
            ClientMsg::Hello { .. } | ClientMsg::Auth { .. } => Err("fora de ordem".into()),
        }
    }

    fn full(&self, id: &str) -> bool {
        self.ids(&format!("friend:{id}:")).len() >= MAX_FRIENDS
    }

    fn put(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.ctx.store.put(key, value)
    }

    fn forget_requests(&mut self, a: &str, b: &str) {
        for key in [
            format!("req:{a}:{b}"),
            format!("req:{b}:{a}"),
            format!("out:{a}:{b}"),
            format!("out:{b}:{a}"),
        ] {
            self.ctx.store.delete(&key);
        }
    }

    /// Cada lado guarda o nome que o outro mandou.
    fn befriend(&mut self, me: &str, other: &str, my_name: &str, their_name: &str) -> Answer {
        if self.full(me) {
            return Err(format!("sua lista já tem {MAX_FRIENDS} amigos"));
        }
        if self.full(other) {
            return Err(format!("a lista dessa pessoa já tem {MAX_FRIENDS} amigos"));
        }
        self.put(&format!("friend:{me}:{other}"), their_name)?;
        self.put(&format!("friend:{other}:{me}"), my_name)?;
        self.forget_requests(me, other);
        self.dirty.extend([me.to_string(), other.to_string()]);
        Ok(Reply::Ok)
    }

    fn invite(&mut self, me: &str, to: &str, name: &str) -> Answer {
        if to == me {
            return Err("esse é o seu próprio código".into());
        }
        if name.len() > 512 || !self.exists(&format!("dev:{to}")) {
            return Err("pedido inválido".into());
        }
        if self.exists(&format!("friend:{me}:{to}")) {
            return Ok(Reply::Ok);
        }
        if let Some(theirs) = self.ctx.store.get(&format!("req:{me}:{to}")) {
            return self.befriend(me, to, name, &theirs);
        }
        if self.full(me) {
            return Err(format!("sua lista já tem {MAX_FRIENDS} amigos"));
        }
        let waiting = self.ids(&format!("req:{to}:"));
        if waiting.len() >= MAX_PENDING && !waiting.iter().any(|id| id == me) {
            return Err("essa pessoa tem pedidos demais esperando".into());
        }
        self.put(&format!("req:{to}:{me}"), name)?;
        self.put(&format!("out:{me}:{to}"), "1")?;
        self.dirty.extend([me.to_string(), to.to_string()]);
        Ok(Reply::Ok)
    }

    fn answer(&mut self, me: &str, from: &str, accept: bool, name: &str) -> Answer {
        let Some(theirs) = self.ctx.store.get(&format!("req:{me}:{from}")) else {
            return Err("esse pedido não existe mais".into());
        };
        if name.len() > 512 {
            return Err("nome grande demais".into());
        }
        if accept {
            return self.befriend(me, from, name, &theirs);
        }
        self.forget_requests(me, from);
        self.dirty.extend([me.to_string(), from.to_string()]);
        Ok(Reply::Ok)
    }

    fn remove(&mut self, me: &str, friend: &str) -> Answer {
        for (owner, reader) in [(me, friend), (friend, me)] {
            for slot in self.ids(&format!("slot:{owner}:")) {
                self.ctx
                    .store
                    .delete(&format!("wrap:{owner}:{slot}:{reader}"));
            }
            self.ctx.store.delete(&format!("friend:{owner}:{reader}"));
        }
        for prefix in [format!("mail:{me}:{friend}:"), format!("mail:{friend}:{me}:")] {
            for (key, _) in self.ctx.store.list(&prefix) {
                self.ctx.store.delete(&key);
            }
        }
        self.forget_requests(me, friend);
        self.dirty.extend([me.to_string(), friend.to_string()]);
        Ok(Reply::Ok)
    }

    fn names(&mut self, me: &str, names: Vec<(String, String)>) -> Answer {
        for (friend, name) in names.into_iter().take(MAX_FRIENDS) {
            let key = format!("friend:{friend}:{me}");
            let changed = self.ctx.store.get(&key).is_some_and(|old| old != name);
            if changed && name.len() <= 512 {
                self.put(&key, &name)?;
                self.dirty.insert(friend);
            }
        }
        Ok(Reply::Ok)
    }

    fn post(&mut self, me: &str, to: &str, id: &str, body: String) -> Answer {
        let wrong = body.is_empty() || body.len() > MAX_MAIL_BODY || !is_hex(id, 32);
        if wrong || !self.exists(&format!("friend:{me}:{to}")) {
            return Err("mensagem inválida".into());
        }
        let now = self.ctx.now_ms;
        let prefix = format!("mail:{to}:{me}:");
        let key = format!("{prefix}{id}");
        let waiting = self.ctx.store.list(&prefix);
        if waiting.len() >= MAX_MAIL && !waiting.iter().any(|(k, _)| *k == key) {
            return Err("há mensagens demais esperando essa pessoa".into());
        }
        let held = Held {
            at: now,
            body: body.clone(),
        };
        let held = serde_json::to_string(&held).map_err(|e| e.to_string())?;
        self.put(&key, &held)?;
        self.out.push(Output::Alarm(now + MAIL_TTL_MS));
        // Conectado, mesmo invisível: recebe já. Quem mandou não fica sabendo.
        let target = self
            .ctx
            .sessions
            .iter()
            .find(|s| s.id.as_deref() == Some(to))
            .map(|s| s.conn);
        if let Some(conn) = target {
            let letter = Letter {
                from: me.to_string(),
                id: id.to_string(),
                body,
                age_ms: 0,
            };
            self.send(conn, &ServerMsg::Mail { letters: vec![letter] });
        }
        Ok(Reply::Ok)
    }

    /// Apaga o que o destinatário já guardou e manda o próximo lote.
    fn got(&mut self, me: &str, letters: Vec<(String, String)>) -> Answer {
        for (from, id) in letters.into_iter().take(MAIL_BATCH) {
            if !is_hex(&from, 64) || !is_hex(&id, 32) {
                continue;
            }
            // Só as minhas: a chave começa por quem está confirmando.
            let key = format!("mail:{me}:{from}:{id}");
            if self.exists(&key) {
                self.ctx.store.delete(&key);
                self.deliver = true;
            }
        }
        Ok(Reply::Ok)
    }

    fn deliver_mail(&mut self, conn: u32) {
        let Some(me) = self.session(conn).and_then(|s| s.id.clone()) else {
            return;
        };
        let now = self.ctx.now_ms;
        let prefix = format!("mail:{me}:");
        let mut letters = Vec::new();
        for (key, value) in self.ctx.store.list(&prefix) {
            let held: Option<Held> = serde_json::from_str(&value).ok();
            let fresh = held.filter(|h| now.saturating_sub(h.at) < MAIL_TTL_MS);
            let (Some(held), Some((from, id))) = (fresh, key[prefix.len()..].split_once(':'))
            else {
                self.ctx.store.delete(&key);
                continue;
            };
            if letters.len() < MAIL_BATCH {
                letters.push(Letter {
                    from: from.to_string(),
                    id: id.to_string(),
                    body: held.body,
                    age_ms: now.saturating_sub(held.at),
                });
            }
        }
        if !letters.is_empty() {
            self.send(conn, &ServerMsg::Mail { letters });
        }
    }

    fn slot(&self, owner: &str, slot: &str) -> Option<Slot> {
        let text = self.ctx.store.get(&format!("slot:{owner}:{slot}"))?;
        serde_json::from_str(&text).ok()
    }

    fn delete_parts(&mut self, owner: &str, slot: &str, meta: &Slot) {
        for n in 0..meta.parts {
            let key = part_key(owner, slot, meta.generation, n);
            self.ctx.store.delete(&key);
        }
    }

    /// Apaga as chaves de leitura e diz quem as tinha.
    fn delete_wraps(&mut self, owner: &str, slot: &str) -> Vec<String> {
        let prefix = format!("wrap:{owner}:{slot}:");
        let readers = self.ids(&prefix);
        for reader in &readers {
            self.ctx.store.delete(&format!("{prefix}{reader}"));
        }
        readers
    }

    fn publish(
        &mut self,
        me: &str,
        slot: &str,
        generation: u64,
        pack: &str,
        wraps: Vec<(String, String)>,
    ) -> Answer {
        if slot.len() != 32 || !slot.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("identificador de modpack inválido".into());
        }
        if pack.len() > MAX_PACK_TEXT {
            return Err("modpack grande demais (máximo de 8 MB)".into());
        }
        let strangers = wraps.iter().any(|(reader, wrap)| {
            wrap.len() > 4096 || !self.exists(&format!("friend:{me}:{reader}"))
        });
        if !pack.is_ascii() || wraps.len() > MAX_FRIENDS || strangers {
            return Err("publicação inválida".into());
        }
        let old = self.slot(me, slot);
        match &old {
            Some(old) if old.generation >= generation => {
                return Err("o servidor já tem uma versão mais nova".into());
            }
            None if self.ids(&format!("slot:{me}:")).len() >= MAX_SHARED => {
                return Err(format!("no máximo {MAX_SHARED} modpacks compartilhados"));
            }
            _ => {}
        }
        // As partes novas primeiro: se faltar espaço, a versão antiga continua.
        let mut meta = Slot {
            generation,
            parts: 0,
        };
        for chunk in pack.as_bytes().chunks(PART) {
            let key = part_key(me, slot, generation, meta.parts);
            let chunk = String::from_utf8_lossy(chunk);
            if let Err(message) = self.put(&key, &chunk) {
                self.delete_parts(me, slot, &meta);
                return Err(message);
            }
            meta.parts += 1;
        }
        let text = serde_json::to_string(&meta).map_err(|e| e.to_string())?;
        self.put(&format!("slot:{me}:{slot}"), &text)?;
        if let Some(old) = old {
            self.delete_parts(me, slot, &old);
        }
        let readers = self.delete_wraps(me, slot);
        self.dirty.extend(readers);
        for (reader, wrap) in wraps {
            self.put(&format!("wrap:{me}:{slot}:{reader}"), &wrap)?;
            self.dirty.insert(reader);
        }
        self.dirty.insert(me.to_string());
        Ok(Reply::Ok)
    }

    fn unpublish(&mut self, me: &str, slot: &str) -> Answer {
        if let Some(meta) = self.slot(me, slot) {
            self.delete_parts(me, slot, &meta);
            self.ctx.store.delete(&format!("slot:{me}:{slot}"));
            let readers = self.delete_wraps(me, slot);
            self.dirty.extend(readers);
            self.dirty.insert(me.to_string());
        }
        Ok(Reply::Ok)
    }

    fn fetch(&mut self, me: &str, owner: &str, slot: &str) -> Answer {
        let denied = || "esse modpack não está compartilhado com você".to_string();
        if !self.exists(&format!("friend:{me}:{owner}"))
            || !self.exists(&format!("wrap:{owner}:{slot}:{me}"))
        {
            return Err(denied());
        }
        let meta = self.slot(owner, slot).ok_or_else(denied)?;
        let mut pack = String::new();
        for n in 0..meta.parts {
            let key = part_key(owner, slot, meta.generation, n);
            pack.push_str(&self.ctx.store.get(&key).ok_or_else(denied)?);
        }
        Ok(Reply::Pack {
            generation: meta.generation,
            pack,
        })
    }

    fn signal(&mut self, me: &str, to: &str, body: String) -> Answer {
        if body.len() > 16 * 1024 || !self.exists(&format!("friend:{me}:{to}")) {
            return Err("sinal inválido".into());
        }
        let conn = self.reachable(to, me).ok_or("a pessoa está offline")?;
        let asked = self
            .ctx
            .sessions
            .iter_mut()
            .find(|s| s.id.as_deref() == Some(me))
            .map(|s| &mut s.asked);
        if let Some(asked) = asked.filter(|a| !a.iter().any(|id| id == to)) {
            asked.push(to.to_string());
            if asked.len() > MAX_FRIENDS {
                asked.remove(0);
            }
        }
        let message = ServerMsg::Signal {
            from: me.to_string(),
            body,
        };
        self.send(conn, &message);
        Ok(Reply::Ok)
    }

    /// Binário: `[32 bytes destino][dados]` sai como `[32 bytes origem][dados]`.
    fn relay(&mut self, conn: u32, frame: &[u8]) {
        let now = self.ctx.now_ms;
        let Some(session) = self.session(conn) else {
            return;
        };
        session.seen_ms = now;
        let Some(me) = session.id.clone() else {
            self.close(conn, CLOSE_PROTOCOL, "fora de ordem");
            return;
        };
        if frame.len() < 32 || frame.len() > MAX_FRAME {
            return;
        }
        let to = hex_encode(&frame[..32]);
        if !self.exists(&format!("friend:{me}:{to}")) {
            return;
        }
        if let (Some(target), Ok(from)) = (self.reachable(&to, &me), key_from_hex(&me)) {
            let data = [&from[..], &frame[32..]].concat();
            self.out.push(Output::Binary(target, data));
        }
    }

    /// Fecha quem parou de dar sinal de vida.
    fn sweep(&mut self, current: u32) {
        let now = self.ctx.now_ms;
        let stale: Vec<u32> = self
            .ctx
            .sessions
            .iter()
            .filter(|s| s.conn != current && now.saturating_sub(s.seen_ms) > STALE_AFTER_MS)
            .map(|s| s.conn)
            .collect();
        for conn in stale {
            self.close(conn, CLOSE_STALE, "sem sinal");
        }
    }

    fn view(&self, me: &str) -> View {
        let friends = self
            .ctx
            .store
            .list(&format!("friend:{me}:"))
            .into_iter()
            .map(|(key, name)| {
                let id = key[key.len() - 64..].to_string();
                let slots = self
                    .ids(&format!("slot:{id}:"))
                    .into_iter()
                    .filter_map(|slot| {
                        let wrap = self.ctx.store.get(&format!("wrap:{id}:{slot}:{me}"))?;
                        Some(ViewSlot {
                            generation: self.slot(&id, &slot)?.generation,
                            slot,
                            wrap,
                        })
                    })
                    .collect();
                ViewFriend {
                    online: self.online(&id).is_some(),
                    id,
                    name,
                    slots,
                }
            })
            .collect();
        let prefix = format!("req:{me}:");
        let incoming = self
            .ctx
            .store
            .list(&prefix)
            .into_iter()
            .map(|(key, name)| ViewPerson {
                id: key[prefix.len()..].to_string(),
                name,
            })
            .collect();
        let mine = self
            .ids(&format!("slot:{me}:"))
            .into_iter()
            .filter_map(|slot| {
                Some(ViewMine {
                    generation: self.slot(me, &slot)?.generation,
                    readers: self.ids(&format!("wrap:{me}:{slot}:")),
                    slot,
                })
            })
            .collect();
        View {
            chat: true,
            klipy: self.ctx.klipy.to_string(),
            friends,
            incoming,
            outgoing: self.ids(&format!("out:{me}:")),
            mine,
        }
    }

    fn push_views(&mut self) {
        for id in std::mem::take(&mut self.dirty) {
            let conns: Vec<u32> = self
                .ctx
                .sessions
                .iter()
                .filter(|s| s.id.as_ref() == Some(&id))
                .map(|s| s.conn)
                .collect();
            if conns.is_empty() {
                continue;
            }
            let view = self.view(&id);
            for conn in conns {
                self.send(conn, &ServerMsg::View { view: view.clone() });
            }
        }
    }
}

/// Apaga o que passou de 3 dias. Devolve quando vence a próxima mensagem.
pub fn purge(store: &mut dyn Store, now_ms: u64) -> Option<u64> {
    let mut next: Option<u64> = None;
    for (key, value) in store.list("mail:") {
        let expires = serde_json::from_str::<Held>(&value).map_or(0, |h| h.at + MAIL_TTL_MS);
        if expires <= now_ms {
            store.delete(&key);
        } else {
            next = Some(next.map_or(expires, |n| n.min(expires)));
        }
    }
    next
}

fn part_key(owner: &str, slot: &str, generation: u64, n: usize) -> String {
    format!("part:{owner}:{slot}:{generation}:{n:04}")
}

#[cfg(test)]
mod tests;
