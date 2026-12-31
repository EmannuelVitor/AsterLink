//! Mensagens entre amigos. O texto sai cifrado deste PC, espera no servidor
//! no máximo 3 dias e fica guardado só no PC de cada um.

use super::*;
use crate::chat::{Content, History, Message, Suggested};
use crate::klipy;
use std::time::{SystemTime, UNIX_EPOCH};

const CHATS: &str = "chat";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// O número da mensagem entra na conta: o servidor não troca uma pela outra.
pub(super) fn chat_context(from: &str, to: &str, id: &str) -> String {
    format!("{}|{id}", context("chat", from, to))
}

impl Node {
    /// Ligado a um servidor que sabe guardar mensagens.
    pub fn chat_ready(&self) -> bool {
        self.status() == Status::Online && self.inner.client().view().chat
    }

    /// A chave que o dono do servidor configurou.
    pub fn klipy_key(&self) -> Option<String> {
        let key = self.inner.client().view().klipy;
        (!key.is_empty()).then_some(key)
    }

    pub fn send_message(&self, friend: &str, content: Content) -> Result<Message> {
        // Pedido de modpack tem caminho próprio (`change`).
        let content = Content {
            change: None,
            ..content
        };
        let content = content
            .clean()
            .ok_or_else(|| anyhow!("escreva alguma coisa"))?;
        if self.status() != Status::Online {
            bail!("sem conexão com o servidor");
        }
        let view = self.inner.client().view();
        if !view.chat {
            bail!("o servidor de vocês ainda não tem chat: o dono precisa publicar a versão nova");
        }
        if !view.friends.iter().any(|f| f.id == friend) {
            bail!("essa pessoa não está na sua lista de amigos");
        }
        let id = hex_encode(&random_bytes::<16>());
        let context = chat_context(self.id(), friend, &id);
        let body = seal(
            &self.inner.key(friend)?,
            &serde_json::to_vec(&content)?,
            &context,
        );
        self.inner.client().request(ClientMsg::Post {
            to: friend.to_string(),
            id: id.clone(),
            body,
        })?;
        let message = Message {
            id,
            mine: true,
            at_ms: now_ms(),
            text: content.text,
            gif: content.gif,
            suggestion: content.suggestion,
        };
        self.inner.record(friend, message.clone())?;
        Ok(message)
    }

    pub fn conversation(&self, friend: &str) -> Vec<Message> {
        self.inner.history(friend).messages
    }

    /// Os mods deste jogo que amigos sugeriram, o mais recente primeiro. Sai
    /// das conversas: apagar a conversa apaga a sugestão.
    pub fn suggestions(&self, game_id: &str) -> Vec<Suggested> {
        let mut got: Vec<(u64, String, String)> = Vec::new();
        for friend in self.friends() {
            for message in self.inner.history(&friend.id).messages {
                if let Some(s) = message.suggestion.filter(|s| !message.mine && s.game == game_id) {
                    got.push((message.at_ms, s.full_name, friend.name.clone()));
                }
            }
        }
        got.sort_by_key(|g| std::cmp::Reverse(g.0));
        let mut listed: Vec<Suggested> = Vec::new();
        for (at_ms, full_name, name) in got {
            match listed.iter_mut().find(|s| s.full_name == full_name) {
                Some(entry) if !entry.from.contains(&name) => entry.from.push(name),
                Some(_) => {}
                None => listed.push(Suggested {
                    full_name,
                    from: vec![name],
                    at_ms,
                }),
            }
        }
        listed
    }

    pub fn mark_read(&self, friend: &str) -> Result<()> {
        let _one = self.inner.chats.lock().unwrap();
        let file = self.inner.chat_file(friend)?;
        let mut history = History::load(&file);
        if history.unread > 0 {
            history.unread = 0;
            history.save(&file)?;
        }
        Ok(())
    }

    /// Apaga a conversa deste PC.
    pub fn clear_chat(&self, friend: &str) -> Result<()> {
        let _one = self.inner.chats.lock().unwrap();
        let file = self.inner.chat_file(friend)?;
        if file.exists() {
            fs::remove_file(file)?;
        }
        Ok(())
    }

    /// Busca de GIFs, direto deste PC para o Klipy.
    pub fn gifs(&self, query: &str, page: u32) -> Result<klipy::Page> {
        let key = self
            .klipy_key()
            .ok_or_else(|| anyhow!("o dono do servidor não configurou a chave do Klipy"))?;
        // Um número estável para o Klipy, que não diz quem é a pessoa.
        let customer = sha256(format!("klipy|{}", self.id()).as_bytes());
        klipy::search(&key, query, page.clamp(1, 100), &customer[..16])
    }
}

impl Inner {
    fn chat_file(&self, friend: &str) -> Result<PathBuf> {
        // O id vira nome de arquivo: só o formato certo passa.
        key_from_hex(friend)?;
        Ok(self.data.join(CHATS).join(format!("{friend}.json")))
    }

    pub(super) fn history(&self, friend: &str) -> History {
        let _one = self.chats.lock().unwrap();
        self.chat_file(friend)
            .map(|file| History::load(&file))
            .unwrap_or_default()
    }

    /// `Ok(false)` = já estava guardada.
    fn record(&self, friend: &str, message: Message) -> Result<bool> {
        let _one = self.chats.lock().unwrap();
        let file = self.chat_file(friend)?;
        let mut history = History::load(&file);
        if !history.add(message) {
            return Ok(false);
        }
        history.save(&file)?;
        Ok(true)
    }

    fn open_letter(&self, letter: &Letter) -> Option<Content> {
        let context = chat_context(&letter.from, &self.identity.id, &letter.id);
        let key = self.key(&letter.from).ok()?;
        let plain = open(&key, &letter.body, &context).ok()?;
        serde_json::from_slice::<Content>(&plain).ok()?.clean()
    }

    /// Mensagens que o servidor entregou. Só confirma o que já está em disco
    /// (ou o que nunca vai abrir), para ele apagar.
    pub(super) fn mail(&self, letters: Vec<Letter>) {
        let friends = self.client().view().friends;
        let mut got = Vec::new();
        let mut news = false;
        for letter in letters {
            if !friends.iter().any(|f| f.id == letter.from) {
                continue;
            }
            if let Some(content) = self.open_letter(&letter).filter(|_| safe_id(&letter.id)) {
                if let Some(change) = content.change {
                    // Só confirma o que ficou guardado.
                    if self.keep_change(&letter.from, change).is_ok() {
                        news = true;
                        got.push((letter.from, letter.id));
                    }
                    continue;
                }
                let message = Message {
                    id: letter.id.clone(),
                    mine: false,
                    at_ms: now_ms().saturating_sub(letter.age_ms.min(MAIL_TTL_MS)),
                    text: content.text,
                    gif: content.gif,
                    suggestion: content.suggestion,
                };
                match self.record(&letter.from, message) {
                    Ok(added) => news |= added,
                    // Disco cheio ou sem permissão: fica no servidor.
                    Err(_) => continue,
                }
            }
            got.push((letter.from, letter.id));
        }
        if !got.is_empty() {
            self.client().notify(ClientMsg::Got { letters: got });
        }
        if news {
            (self.on_change)();
        }
    }
}
