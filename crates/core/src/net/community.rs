//! Convites e pedidos do modpack comunitário. Os pedidos viajam cifrados pela
//! mesma caixa do chat, sem entrar na conversa.

use super::*;
use crate::chat::Content;
use crate::community::{self as rules, Change, Circle, Incoming, Setting, Toggle};
use crate::link::sha256;
use crate::pack::PackMod;
use std::collections::BTreeMap;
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

    /// Liga ou desliga o `.zip` dos convidados. Desligado, o que esperava na
    /// fila sai.
    pub fn set_accept_files(&self, game_id: &str, profile: &str, accept: bool) -> Result<()> {
        let opened = Profile::open(&self.inner.data, game_id, profile)?;
        if Follow::load(&opened).is_some() {
            bail!("este perfil é de um amigo; faça uma cópia para chamar gente");
        }
        let mut circle = Circle::load(&opened);
        circle.files = accept;
        circle.save(&opened)?;
        if !accept {
            let shared = self.inner.book.lock().unwrap().shared.clone();
            if let Some(entry) = shared
                .iter()
                .find(|s| s.game_id == game_id && s.profile == profile)
            {
                self.inner
                    .edit_inbox(|asked| {
                        if asked.change.slot == entry.slot {
                            asked.change.drop_files(|_| true);
                        }
                    })?;
            }
        }
        Ok(())
    }

    pub fn accept_files(&self, game_id: &str, profile: &str) -> bool {
        Profile::open(&self.inner.data, game_id, profile).is_ok_and(|p| Circle::load(&p).files)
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
        if follow.files != wrap.files {
            follow.files = wrap.files;
            changed = true;
        }
        if follow.settings != wrap.settings {
            follow.settings = wrap.settings;
            changed = true;
        }
        if follow.toggles != wrap.toggles {
            follow.toggles = wrap.toggles;
            changed = true;
        }
        let has_file = |c: &Change| c.add.iter().any(|m| m.local);
        if !follow.files && follow.pending.iter().any(has_file) {
            // O dono deixou de aceitar: os arquivos que esperavam saem.
            follow.pending.iter_mut().for_each(|c| c.drop_files(|_| true));
            follow.pending.retain(|c| !c.is_empty());
            follow.revision.clear();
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
        let mut add = add;
        for wanted in add.iter_mut().filter(|m| m.local) {
            if !follow.files {
                bail!("{} não aceita .zip neste modpack", follow.owner_name);
            }
            let zip = manager::local_zip(&profile, &wanted.full_name)?;
            if zip.len() as u64 > MAX_FILE {
                bail!("o arquivo passa de 200 MB");
            }
            wanted.hash = sha256(&zip);
        }
        // Um arquivo trocado ou tirado não existe mais aqui: o pedido antigo
        // dele não pode ficar esperando.
        let replaced: Vec<&str> = add
            .iter()
            .map(|m| m.full_name.as_str())
            .chain(remove.iter().map(String::as_str))
            .collect();
        for change in follow.pending.iter_mut() {
            change.drop_files(|name| replaced.contains(&name));
        }
        follow.pending.retain(|c| !c.is_empty());
        for change in rules::split(&follow.slot, add, remove) {
            if !change.valid() {
                bail!("essa mudança não pode ir para o modpack");
            }
            follow.pending.push(change);
        }
        // Guardado antes de sair: o dono pede o arquivo assim que o recebe.
        follow.save(&profile)?;
        if self.send_changes(&mut follow) {
            follow.save(&profile)?;
        }
        Ok(())
    }

    /// Do lado do convidado: opções de `.cfg` que ele mudou. Quem chama grava o
    /// arquivo daqui.
    pub fn change_settings(
        &self,
        game_id: &str,
        local_profile: &str,
        settings: Vec<Setting>,
    ) -> Result<()> {
        let profile = Profile::open(&self.inner.data, game_id, local_profile)?;
        let mut follow =
            Follow::load(&profile).ok_or_else(|| anyhow!("este perfil não segue ninguém"))?;
        if !follow.community {
            bail!("só quem foi convidado pode mexer neste modpack");
        }
        if !follow.settings {
            bail!("{} precisa atualizar o AsterLink para receber configurações", follow.owner_name);
        }
        if settings.is_empty() {
            return Ok(());
        }
        if !settings.iter().all(Setting::valid) {
            bail!("essa configuração não pode ir para o modpack");
        }
        // De cada opção, só a última escolha fica esperando.
        for change in follow.pending.iter_mut() {
            change.configs.retain(|old| !settings.iter().any(|new| new.same(old)));
        }
        follow.pending.retain(|c| !c.is_empty());
        follow.pending.extend(rules::split_settings(&follow.slot, settings));
        follow.save(&profile)?;
        if self.send_changes(&mut follow) {
            follow.save(&profile)?;
        }
        Ok(())
    }

    /// Do lado do convidado: mods que ele ligou ou desligou. Quem chama já mudou
    /// o perfil daqui.
    pub fn change_enabled(
        &self,
        game_id: &str,
        local_profile: &str,
        toggles: Vec<Toggle>,
    ) -> Result<()> {
        let profile = Profile::open(&self.inner.data, game_id, local_profile)?;
        let mut follow =
            Follow::load(&profile).ok_or_else(|| anyhow!("este perfil não segue ninguém"))?;
        if !follow.community {
            bail!("só quem foi convidado pode mexer neste modpack");
        }
        if !follow.toggles {
            bail!("{} precisa atualizar o AsterLink para você ligar e desligar mods", follow.owner_name);
        }
        if toggles.is_empty() {
            return Ok(());
        }
        // De cada mod, só a última escolha fica esperando.
        for change in follow.pending.iter_mut() {
            change.toggles.retain(|old| !toggles.iter().any(|new| new.full_name == old.full_name));
        }
        follow.pending.retain(|c| !c.is_empty());
        for change in rules::split_toggles(&follow.slot, toggles) {
            if !change.valid() {
                bail!("essa mudança não pode ir para o modpack");
            }
            follow.pending.push(change);
        }
        follow.save(&profile)?;
        if self.send_changes(&mut follow) {
            follow.save(&profile)?;
        }
        Ok(())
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
        let mut change = Change {
            sent_ms: 0,
            ..change.clone()
        };
        // Da Thunderstore, o dono só usa nome e versão; o resto não caberia num
        // pedido com muitos mods.
        for m in change.add.iter_mut().filter(|m| !m.local) {
            m.description.clear();
            m.icon.clear();
            m.dependencies.clear();
        }
        let content = Content {
            change: Some(change),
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
                if !self.accept_files(&entry.game_id, &entry.profile) {
                    asked.change.drop_files(|_| true);
                    if asked.change.is_empty() {
                        return None;
                    }
                }
                asked.name = friend.name.clone();
                asked.game_id = entry.game_id.clone();
                asked.profile = entry.profile.clone();
                Some(asked)
            })
            .collect()
    }

    /// Os `.zip` de um pedido, buscados no PC de quem pediu. `None`: ainda não
    /// deu (a pessoa precisa estar com o app aberto).
    pub fn change_files(&self, asked: &Incoming) -> Option<BTreeMap<String, Vec<u8>>> {
        let mut files = BTreeMap::new();
        for wanted in asked.change.add.iter().filter(|m| m.local) {
            let want = Want::Offered {
                game_id: asked.game_id.clone(),
                slot: asked.change.slot.clone(),
                full_name: wanted.full_name.clone(),
            };
            match self.fetch(&asked.from, want) {
                Ok(zip) => files.insert(wanted.full_name.clone(), zip),
                Err(error) => {
                    if error.to_string() == rules::GONE {
                        let _ = self.inner.edit_inbox(|c| {
                            if c.change.id == asked.change.id {
                                c.change.drop_files(|name| name == wanted.full_name);
                            }
                        });
                    }
                    return None;
                }
            };
        }
        Some(files)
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

    /// Mexe na fila e tira o que ficou vazio.
    fn edit_inbox(&self, edit: impl Fn(&mut Incoming)) -> Result<()> {
        let _one = self.chats.lock().unwrap();
        let mut inbox = self.read_inbox();
        inbox.iter_mut().for_each(edit);
        inbox.retain(|c| !c.change.is_empty());
        self.write_inbox(&inbox)
    }

    /// Guarda um pedido que chegou. Repetido (mandado de novo) não entra duas
    /// vezes.
    pub(super) fn keep_change(&self, from: &str, change: Change) -> Result<()> {
        let _one = self.chats.lock().unwrap();
        let mut inbox = self.read_inbox();
        if inbox.iter().any(|c| c.change.id == change.id) || inbox.len() >= MAX_INBOX {
            return Ok(());
        }
        // Quem trocou ou tirou um arquivo não tem mais o antigo para mandar, e de
        // cada opção vale a escolha mais nova.
        for older in inbox.iter_mut() {
            if older.from == from && older.change.slot == change.slot {
                let newer = &change.configs;
                older.change.configs.retain(|old| !newer.iter().any(|new| new.same(old)));
                let chosen = &change.toggles;
                older.change.toggles.retain(|old| !chosen.iter().any(|new| new.full_name == old.full_name));
                older.change.drop_files(|name| {
                    change.add.iter().any(|m| m.full_name == name)
                        || change.remove.iter().any(|n| n == name)
                });
            }
        }
        inbox.retain(|c| !c.change.is_empty());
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
