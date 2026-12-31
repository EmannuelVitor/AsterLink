//! A party: convites, o estado de cada um e o fim, tudo cifrado entre amigos.
//! O anfitrião é quem manda; nada disso vai para o disco.

use super::{clean_name, safe_id, Inner, Node, Shared};
use crate::modlog;
use crate::party::{clean_code, Invite, Member, ModReport, Party, PartyMember, Step};
use anyhow::{anyhow, bail, Result};
use modlink_proto::*;

/// Guardado só na memória.
#[derive(Default)]
pub(super) struct Parties {
    pub(super) current: Option<Party>,
    pub(super) invites: Vec<Invite>,
    /// A ligação caiu: o convidado precisa contar de novo como está.
    pub(super) resend: bool,
}

/// O que sai para os convidados quando algo muda.
fn state_for(party: &Party) -> Vec<(String, Body)> {
    let members: Vec<PartyMember> = party
        .members
        .iter()
        .map(|m| PartyMember {
            name: m.name.clone(),
            step: m.step,
        })
        .collect();
    let state = Body::PartyState {
        party: party.id.clone(),
        started: party.started,
        code: party.code.clone(),
        members,
    };
    party
        .members
        .iter()
        .filter(|m| m.step != Step::Left)
        .map(|m| (m.id.clone(), state.clone()))
        .collect()
}

impl Node {
    pub fn party(&self) -> Option<Party> {
        self.inner.party.lock().unwrap().current.clone()
    }

    pub fn party_invites(&self) -> Vec<Invite> {
        self.inner.party.lock().unwrap().invites.clone()
    }

    /// Cria a party deste PC e liga o compartilhamento do perfil, se preciso.
    /// Falta publicar (`publish_changed`) antes de chamar alguém.
    pub fn start_party(&self, game_id: &str, profile: &str, host_steam: u64) -> Result<()> {
        let inner = &self.inner;
        let mut parties = inner.party.lock().unwrap();
        if parties.current.is_some() {
            bail!("você já está numa party; saia dela primeiro");
        }
        let (slot, temporary) = {
            let mut book = inner.book.lock().unwrap();
            let found = book
                .shared
                .iter()
                .find(|s| s.game_id == game_id && s.profile == profile);
            match found {
                Some(shared) => (shared.slot.clone(), shared.temporary),
                None => {
                    let slot = hex_encode(&random_bytes::<16>());
                    book.shared.push(Shared {
                        game_id: game_id.into(),
                        profile: profile.into(),
                        slot: slot.clone(),
                        temporary: true,
                        ..Shared::default()
                    });
                    inner.save(&book)?;
                    (slot, true)
                }
            }
        };
        parties.current = Some(Party {
            id: hex_encode(&random_bytes::<8>()),
            hosting: true,
            host: String::new(),
            host_name: inner.name.lock().unwrap().clone(),
            game_id: game_id.into(),
            profile: profile.into(),
            slot,
            temporary,
            host_steam,
            started: false,
            code: String::new(),
            members: Vec::new(),
            step: Step::Ready,
            mods: None,
        });
        drop(parties);
        (inner.on_change)();
        Ok(())
    }

    /// Chama um amigo para a party que este PC criou.
    pub fn invite_to_party(&self, friend: &str) -> Result<()> {
        let inner = &self.inner;
        let party = self.party().filter(|p| p.hosting);
        let party = party.ok_or_else(|| anyhow!("crie a party primeiro"))?;
        let name = self
            .friends()
            .into_iter()
            .find(|f| f.id == friend)
            .ok_or_else(|| anyhow!("essa pessoa não está na sua lista de amigos"))?
            .name;
        if !inner.client().friend_online(friend) {
            bail!("o amigo está offline");
        }
        let published = inner
            .book
            .lock()
            .unwrap()
            .shared
            .iter()
            .any(|s| s.slot == party.slot && s.generation > 0);
        if !published {
            bail!("o modpack ainda não foi publicado; feche o jogo e tente de novo");
        }
        let others = party.members.iter().filter(|m| m.id != friend);
        if others.filter(|m| m.step != Step::Left).count() >= MAX_PARTY {
            bail!("a party está cheia");
        }
        let invite = Body::PartyInvite {
            party: party.id.clone(),
            game_id: party.game_id.clone(),
            profile: party.profile.clone(),
            slot: party.slot.clone(),
            temporary: party.temporary,
            host_steam: party.host_steam,
        };
        // Antes de mandar: a resposta pode chegar primeiro que a confirmação.
        inner.change_hosted(&party.id, |current| {
            current.members.retain(|m| m.id != friend);
            current.members.push(Member {
                id: friend.into(),
                name,
                step: Step::Invited,
                mods: None,
            });
        });
        let sent = inner.seal_body(friend, &invite).and_then(|body| {
            inner.client().request(ClientMsg::Signal {
                to: friend.into(),
                body,
            })
        });
        if let Err(error) = sent {
            inner.change_hosted(&party.id, |current| {
                current.members.retain(|m| m.id != friend);
            });
            return Err(error);
        }
        Ok(())
    }

    /// Entra na party de um convite. O modpack fica por conta de quem chama.
    pub fn accept_party(&self, party: &str) -> Result<Party> {
        let inner = &self.inner;
        let joined = {
            let mut parties = inner.party.lock().unwrap();
            if parties.current.is_some() {
                bail!("você já está numa party; saia dela primeiro");
            }
            let position = parties.invites.iter().position(|i| i.party == party);
            let invite = parties
                .invites
                .remove(position.ok_or_else(|| anyhow!("esse convite não vale mais"))?);
            let joined = Party {
                id: invite.party,
                hosting: false,
                host: invite.host,
                host_name: invite.host_name,
                game_id: invite.game_id,
                profile: invite.profile,
                slot: invite.slot,
                temporary: invite.temporary,
                host_steam: invite.host_steam,
                started: false,
                code: String::new(),
                members: Vec::new(),
                step: Step::Preparing,
                mods: None,
            };
            parties.current = Some(joined.clone());
            joined
        };
        inner.send_step(&joined.host, &joined.id, joined.step);
        (inner.on_change)();
        Ok(joined)
    }

    pub fn decline_party(&self, party: &str) {
        let inner = &self.inner;
        let declined = {
            let mut parties = inner.party.lock().unwrap();
            let position = parties.invites.iter().position(|i| i.party == party);
            position.map(|p| parties.invites.remove(p))
        };
        if let Some(invite) = declined {
            inner.send_step(&invite.host, &invite.party, Step::Left);
            (inner.on_change)();
        }
    }

    /// Como este PC está. Num convidado, o anfitrião fica sabendo.
    pub fn set_party_step(&self, step: Step) {
        let inner = &self.inner;
        let tell = {
            let mut parties = inner.party.lock().unwrap();
            let Some(current) = parties.current.as_mut() else {
                return;
            };
            if current.step == step {
                return;
            }
            current.step = step;
            (!current.hosting).then(|| (current.host.clone(), current.id.clone()))
        };
        if let Some((host, party)) = tell {
            inner.send_step(&host, &party, step);
        }
        (inner.on_change)();
    }

    /// O que o registro dos mods deste PC mostrou. Num convidado, o anfitrião
    /// fica sabendo.
    pub fn set_party_mods(&self, report: ModReport) {
        let inner = &self.inner;
        let report = modlog::clean(report);
        let tell = {
            let mut parties = inner.party.lock().unwrap();
            let Some(current) = parties.current.as_mut() else {
                return;
            };
            if current.mods.as_ref() == Some(&report) {
                return;
            }
            current.mods = Some(report.clone());
            (!current.hosting).then(|| (current.host.clone(), current.id.clone()))
        };
        if let Some((host, party)) = tell {
            inner.send_body(&host, &Body::PartyMods { party, report });
        }
        (inner.on_change)();
    }

    /// Os mods mudaram ou o jogo vai abrir de novo: a conferência anterior sai
    /// da tela, aqui e no anfitrião.
    pub fn clear_party_mods(&self) {
        let inner = &self.inner;
        let tell = {
            let mut parties = inner.party.lock().unwrap();
            let Some(current) = parties.current.as_mut() else {
                return;
            };
            if current.mods.take().is_none() {
                return;
            }
            (!current.hosting).then(|| (current.host.clone(), current.id.clone()))
        };
        if let Some((host, party)) = tell {
            inner.send_body(&host, &Body::PartyModsCleared { party });
        }
        (inner.on_change)();
    }

    /// Anfitrião: os convidados já podem abrir o jogo, ou voltam a esperar.
    pub fn set_party_started(&self, started: bool) {
        if let Some(party) = self.party() {
            self.inner
                .change_hosted(&party.id, |current| current.started = started);
        }
    }

    pub fn set_party_code(&self, code: &str) {
        if let Some(party) = self.party() {
            let code = clean_code(code);
            self.inner
                .change_hosted(&party.id, |current| current.code = code);
        }
    }

    /// Anfitrião: encerra para todos e desfaz o compartilhamento que a party
    /// ligou. Convidado: sai.
    pub fn leave_party(&self) {
        let inner = &self.inner;
        let Some(party) = inner.party.lock().unwrap().current.take() else {
            return;
        };
        if party.hosting {
            let end = Body::PartyEnd {
                party: party.id.clone(),
            };
            for member in party.members.iter().filter(|m| m.step != Step::Left) {
                inner.send_body(&member.id, &end);
            }
            // Se a pessoa ligou o compartilhamento por conta própria, fica.
            let ours = inner
                .book
                .lock()
                .unwrap()
                .shared
                .iter()
                .any(|s| s.slot == party.slot && s.temporary);
            if ours {
                let _ = self.set_shared(&party.game_id, &party.profile, false);
            }
        } else {
            inner.send_step(&party.host, &party.id, Step::Left);
        }
        (inner.on_change)();
    }
}

impl Inner {
    pub(super) fn send_body(&self, friend: &str, body: &Body) {
        if let Ok(body) = self.seal_body(friend, body) {
            self.client().notify(ClientMsg::Signal {
                to: friend.into(),
                body,
            });
        }
    }

    fn send_step(&self, host: &str, party: &str, step: Step) {
        let party = party.into();
        self.send_body(host, &Body::PartyStep { party, step });
    }

    /// Muda a party que este PC criou e conta aos convidados.
    fn change_hosted(&self, party: &str, change: impl FnOnce(&mut Party)) {
        // Sem a fila, a foto antiga de uma linha passa na frente da nova de outra
        // e o convidado fica esperando.
        let order = self.party_order.lock().unwrap();
        let messages = {
            let mut parties = self.party.lock().unwrap();
            let current = parties.current.as_mut();
            let Some(current) = current.filter(|c| c.hosting && c.id == party) else {
                return;
            };
            change(current);
            state_for(current)
        };
        for (friend, body) in messages {
            self.send_body(&friend, &body);
        }
        drop(order);
        (self.on_change)();
    }

    /// Uma mensagem de party. Chamado na linha do servidor: não pode esperar.
    pub(super) fn party_signal(&self, from: &str, body: Body) {
        match body {
            Body::PartyInvite {
                party,
                game_id,
                profile,
                slot,
                temporary,
                host_steam,
            } => {
                let view = self.client().view();
                let Some(friend) = view.friends.iter().find(|f| f.id == from) else {
                    return;
                };
                // O nome do jogo vira pasta: nada de caminhos.
                if !safe_id(&game_id) || !safe_id(&slot) || !safe_id(&party) {
                    return;
                }
                let invite = Invite {
                    party,
                    host: from.into(),
                    host_name: self.open_name(from, &friend.name),
                    game_id,
                    profile: super::profile_title(&profile),
                    slot,
                    temporary,
                    host_steam,
                };
                let mut parties = self.party.lock().unwrap();
                if let Some(current) = parties.current.as_ref().filter(|c| c.host == from) {
                    if current.id == invite.party {
                        return;
                    }
                    // Ele começou outra: a antiga acabou.
                    parties.current = None;
                }
                parties.invites.retain(|i| i.host != from);
                if parties.invites.len() < MAX_FRIENDS {
                    parties.invites.push(invite);
                }
                drop(parties);
                (self.on_change)();
            }
            Body::PartyStep { party, step } => {
                let known = self.party.lock().unwrap().current.as_ref().is_some_and(|c| {
                    c.members.iter().any(|m| m.id == from && m.step != step)
                });
                if known {
                    self.change_hosted(&party, |current| {
                        for member in current.members.iter_mut().filter(|m| m.id == from) {
                            member.step = step;
                        }
                    });
                }
            }
            Body::PartyMods { party, report } => {
                let report = modlog::clean(report);
                let news = self.party.lock().unwrap().current.as_ref().is_some_and(|c| {
                    c.members.iter().any(|m| m.id == from && m.mods.as_ref() != Some(&report))
                });
                if news {
                    self.change_hosted(&party, |current| {
                        for member in current.members.iter_mut().filter(|m| m.id == from) {
                            member.mods = Some(report.clone());
                        }
                    });
                }
            }
            Body::PartyModsCleared { party } => {
                let had = self.party.lock().unwrap().current.as_ref().is_some_and(|c| {
                    c.members.iter().any(|m| m.id == from && m.mods.is_some())
                });
                if had {
                    self.change_hosted(&party, |current| {
                        for member in current.members.iter_mut().filter(|m| m.id == from) {
                            member.mods = None;
                        }
                    });
                }
            }
            Body::PartyState {
                party,
                started,
                code,
                members,
            } => {
                let mut parties = self.party.lock().unwrap();
                let current = parties.current.as_mut();
                let Some(current) =
                    current.filter(|c| !c.hosting && c.host == from && c.id == party)
                else {
                    return;
                };
                current.started = started;
                current.code = clean_code(&code);
                current.members = members
                    .into_iter()
                    .take(MAX_PARTY)
                    .map(|m| Member {
                        id: String::new(),
                        name: clean_name(&m.name),
                        step: m.step,
                        mods: None,
                    })
                    .collect();
                drop(parties);
                (self.on_change)();
            }
            Body::PartyEnd { party } => {
                let mut parties = self.party.lock().unwrap();
                parties
                    .invites
                    .retain(|i| !(i.host == from && i.party == party));
                if parties
                    .current
                    .as_ref()
                    .is_some_and(|c| !c.hosting && c.host == from && c.id == party)
                {
                    parties.current = None;
                }
                drop(parties);
                (self.on_change)();
            }
            _ => {}
        }
    }

    /// Chegou a visão do servidor: quem saiu, saiu da party também.
    pub(super) fn party_presence(&self, friends: &[ViewFriend]) {
        let online = |id: &str| friends.iter().any(|f| f.id == id && f.online);
        let (hosted, resend) = {
            let mut parties = self.party.lock().unwrap();
            parties.invites.retain(|i| online(&i.host));
            let mut hosted = None;
            let mut resend = None;
            let again = parties.resend;
            match parties.current.as_ref() {
                Some(c) if !c.hosting && !online(&c.host) => parties.current = None,
                Some(c) if !c.hosting && again => {
                    resend = Some((c.host.clone(), c.id.clone(), c.step, c.mods.clone()));
                    parties.resend = false;
                }
                Some(c) if c.hosting => {
                    let gone = c
                        .members
                        .iter()
                        .any(|m| m.step != Step::Left && !online(&m.id));
                    hosted = gone.then(|| c.id.clone());
                }
                _ => {}
            }
            (hosted, resend)
        };
        if let Some(party) = hosted {
            self.change_hosted(&party, |current| {
                for member in current.members.iter_mut().filter(|m| !online(&m.id)) {
                    member.step = Step::Left;
                }
            });
        }
        if let Some((host, party, step, mods)) = resend {
            self.send_step(&host, &party, step);
            if let Some(report) = mods {
                self.send_body(&host, &Body::PartyMods { party, report });
            }
        }
    }

    /// A nossa ligação mudou.
    pub(super) fn party_reconnect(&self) {
        let mut parties = self.party.lock().unwrap();
        parties.resend = parties.current.as_ref().is_some_and(|c| !c.hosting);
    }
}
