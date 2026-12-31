//! Convites e pedidos do modpack comunitário. Os pedidos viajam cifrados pela
//! mesma caixa do chat, sem entrar na conversa.

use super::*;
use crate::chat::Content;
use crate::community::{self as rules, Change, Circle, Incoming};
use crate::pack::PackMod;
use std::time::{SystemTime, UNIX_EPOCH};

/// Pedidos que chegaram e ainda não foram atendidos.
const INBOX: &str = "community-inbox.json";
const MAX_INBOX: usize = 200;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Node {
    /// Escolhe quem pode pôr e tirar mods. Com convidados, o perfil passa a ser
    /// compartilhado.
    pub fn set_members(&self, game_id: &str, profile: &str, members: &[String]) -> Result<()> {
        let opened = Profile::open(&self.inner.data, game_id, profile)?;
        if Follow::load(&opened).is_some() {
            bail!("este perfil é de um amigo; faça uma cópia para chamar gente");
        }
        let mut circle = Circle::load(&opened);
        circle.members = members.iter().cloned().collect();
        circle.save(&opened)?;
        if !members.is_empty() {
            self.set_shared(game_id, profile, true)?;
        }
        Ok(())
    }

    pub fn members(&self, game_id: &str, profile: &str) -> Vec<String> {
        Profile::open(&self.inner.data, game_id, profile)
            .map(|p| Circle::load(&p).members.into_iter().collect())
            .unwrap_or_default()
    }

    /// Vê no envelope do dono se fui convidado e o que ele já atendeu, e manda
    /// de novo o que ficou sem resposta. Não baixa o modpack. `Some` quando o
    /// convite chegou (`true`) ou foi retirado (`false`).
    pub fn refresh_follow(&self, game_id: &str, local_profile: &str) -> Result<Option<bool>> {
        let profile = Profile::open(&self.inner.data, game_id, local_profile)?;
        let Some(mut follow) = Follow::load(&profile) else {
            return Ok(None);
        };
        let wraps = self.wraps(&follow.owner)?;
        let found = wraps
            .into_iter()
            .find(|(p, _)| p.slot == follow.slot && p.game_id == game_id);
        // Sem envelope, ou um antigo: quem reclama é a sincronização.
        let Some((_, wrap)) = found.filter(|(_, w)| w.generation >= follow.generation) else {
            return Ok(None);
        };
        let mut changed = false;
        let mut invite = None;
        if follow.community != wrap.community {
            follow.community = wrap.community;
            invite = Some(wrap.community);
            if !wrap.community {
                // O que não foi aceito sai: o perfil volta ao do dono.
                follow.pending.clear();
                follow.revision.clear();
            }
            changed = true;
        }
        let waiting_for = follow.pending.len();
        follow.pending.retain(|c| !wrap.applied.contains(&c.id));
        if follow.pending.len() != waiting_for {
            // O dono respondeu: confere de novo com o que ele ficou.
            follow.revision.clear();
            changed = true;
        }
        changed |= self.send_changes(&mut follow);
        if changed {
            follow.save(&profile)?;
        }
        Ok(invite)
    }

    /// Do lado do convidado: o perfil já foi mudado aqui; avisa o dono.
    pub fn change(
        &self,
        game_id: &str,
        local_profile: &str,
        add: Vec<PackMod>,
        remove: Vec<String>,
    ) -> Result<()> {
        let profile = Profile::open(&self.inner.data, game_id, local_profile)?;
        let mut follow =
            Follow::load(&profile).ok_or_else(|| anyhow!("este perfil não segue ninguém"))?;
        if !follow.community {
            bail!("só quem foi convidado pode mexer neste modpack");
        }
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        for change in rules::split(&follow.slot, add, remove) {
            if !change.valid() {
                bail!("essa mudança não pode ir para o modpack");
            }
            follow.pending.push(change);
        }
        self.send_changes(&mut follow);
        follow.save(&profile)
    }

    /// Manda o que ainda não saiu, ou saiu há tempo demais sem resposta. O que
    /// falhar fica para a próxima.
    pub(super) fn send_changes(&self, follow: &mut Follow) -> bool {
        let now = now_ms();
        let owner = follow.owner.clone();
        let mut sent = false;
        for change in follow.pending.iter_mut().filter(|c| c.due(now)) {
            if self.send_change(&owner, change).is_ok() {
                change.sent_ms = now;
                sent = true;
            }
        }
        sent
    }

    fn send_change(&self, owner: &str, change: &Change) -> Result<()> {
        if !self.chat_ready() {
            bail!("sem conexão com o servidor");
        }
        let id = hex_encode(&random_bytes::<16>());
        let content = Content {
            change: Some(Change {
                sent_ms: 0,
                ..change.clone()
            }),
            ..Content::default()
        };
        let context = chat::chat_context(self.id(), owner, &id);
        let body = seal(&self.inner.key(owner)?, &serde_json::to_vec(&content)?, &context);
        self.inner.client().request(ClientMsg::Post {
            to: owner.to_string(),
            id,
            body,
        })?;
        Ok(())
    }

    /// Do lado do dono: os pedidos de quem ainda é convidado.
    pub fn changes(&self) -> Vec<Incoming> {
        let friends = self.friends();
        let shared = self.inner.book.lock().unwrap().shared.clone();
        self.inner
            .inbox()
            .into_iter()
            .filter_map(|mut asked| {
                let entry = shared.iter().find(|s| s.slot == asked.change.slot)?;
                let friend = friends.iter().find(|f| f.id == asked.from)?;
                if !self.members(&entry.game_id, &entry.profile).contains(&asked.from) {
                    return None;
                }
                asked.name = friend.name.clone();
                asked.game_id = entry.game_id.clone();
                asked.profile = entry.profile.clone();
                Some(asked)
            })
            .collect()
    }

    /// O pedido foi atendido: sai da fila e quem pediu é avisado na próxima
    /// publicação.
    pub fn finish_change(&self, id: &str) -> Result<()> {
        if let Some(asked) = self.changes().into_iter().find(|c| c.change.id == id) {
            let profile = Profile::open(&self.inner.data, &asked.game_id, &asked.profile)?;
            let mut circle = Circle::load(&profile);
            circle.accept(&asked.from, id);
            circle.save(&profile)?;
        }
        let _one = self.inner.chats.lock().unwrap();
        let mut inbox = self.inner.read_inbox();
        inbox.retain(|c| c.change.id != id);
        self.inner.write_inbox(&inbox)
    }
}

impl Inner {
    fn read_inbox(&self) -> Vec<Incoming> {
        fs::read(self.data.join(INBOX))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write_inbox(&self, inbox: &[Incoming]) -> Result<()> {
        fs::write(self.data.join(INBOX), serde_json::to_vec(inbox)?)?;
        Ok(())
    }

    fn inbox(&self) -> Vec<Incoming> {
        let _one = self.chats.lock().unwrap();
        self.read_inbox()
    }

    /// Guarda um pedido que chegou. Repetido (mandado de novo) não entra duas
    /// vezes.
    pub(super) fn keep_change(&self, from: &str, change: Change) -> Result<()> {
        let _one = self.chats.lock().unwrap();
        let mut inbox = self.read_inbox();
        if inbox.iter().any(|c| c.change.id == change.id) || inbox.len() >= MAX_INBOX {
            return Ok(());
        }
        inbox.push(Incoming {
            from: from.to_string(),
            name: String::new(),
            game_id: String::new(),
            profile: String::new(),
            change,
        });
        self.write_inbox(&inbox)
    }
}
