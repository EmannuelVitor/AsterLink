//! Modpack comunitário: amigos convidados põem e tiram mods.
//!
//! O modpack continua sendo do dono, e só o PC dele publica. Quem foi
//! convidado muda o próprio perfil e manda o pedido; o PC do dono aplica e
//! publica de novo. Enquanto o dono não responde, o pedido continua valendo no
//! perfil de quem pediu.

use crate::link::sha256;
use crate::manager::{self, InstallEnv};
use crate::pack::{Pack, PackMod};
use crate::paths::is_package_name;
use crate::profile::{InstalledMod, Profile};
use crate::store::{Index, Want};
use anyhow::Result;
use modlink_proto::{hex_encode, random_bytes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

/// Fica no perfil do dono; não vai junto em cópias.
pub(crate) const FILE: &str = "community.json";
/// Mods num pedido só: um mod com todas as dependências cabe com folga.
const MAX_CHANGE: usize = 60;
/// Pedidos aceitos lembrados por convidado, para ele saber que pode esquecer.
const KEEP_APPLIED: usize = 20;
/// Sem resposta, o pedido é mandado de novo: o servidor só guarda por 3 dias.
pub(crate) const RESEND_MS: u64 = 12 * 60 * 60 * 1000;
/// Resposta de quem não tem mais o arquivo pedido para o modpack: não adianta
/// pedir de novo.
pub(crate) const GONE: &str = "esse arquivo não está mais no pedido";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub id: String,
    /// Qual modpack, no servidor.
    pub slot: String,
    pub add: Vec<PackMod>,
    pub remove: Vec<String>,
    /// Quando foi mandado por último; 0 = ainda não saiu.
    pub sent_ms: u64,
}

impl Change {
    /// O que se aceita de outro PC: nomes e versões que não viram caminho de
    /// arquivo, e o resumo do `.zip` quando o mod não vem da Thunderstore.
    pub fn valid(&self) -> bool {
        let hex = |text: &str| text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit());
        let version = |v: &str| {
            !v.is_empty() && v.len() <= 32 && v.chars().all(|c| c.is_ascii_digit() || c == '.')
        };
        let size = self.add.len() + self.remove.len();
        hex(&self.id)
            && hex(&self.slot)
            && (1..=MAX_CHANGE).contains(&size)
            && self.add.iter().all(|m| {
                let checked = m.hash.len() == 64 && m.hash.chars().all(|c| c.is_ascii_hexdigit());
                // A versão de um zip local é o que o autor escreveu, e não
                // vira nome de arquivo.
                let plain = if m.local {
                    checked && !m.version.is_empty() && m.version.len() <= 32
                } else {
                    version(&m.version)
                };
                plain && is_package_name(&m.full_name)
            })
            && self.remove.iter().all(|name| is_package_name(name))
    }

    /// Tira os `.zip` escolhidos. O que vem da Thunderstore fica.
    pub(crate) fn drop_files(&mut self, which: impl Fn(&str) -> bool) {
        self.add.retain(|m| !(m.local && which(&m.full_name)));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }

    pub(crate) fn due(&self, now_ms: u64) -> bool {
        self.sent_ms == 0 || now_ms.saturating_sub(self.sent_ms) > RESEND_MS
    }
}

/// Um pedido esperando no PC do dono.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Incoming {
    /// Id de quem pediu.
    pub from: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub profile: String,
    pub change: Change,
}

/// Quem pode mexer num perfil do dono, e o que já foi atendido.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Circle {
    pub members: BTreeSet<String>,
    /// Aceito `.zip` dos convidados.
    pub files: bool,
    /// `(de quem, id do pedido)`, do mais antigo ao mais novo.
    pub applied: Vec<(String, String)>,
}

impl Circle {
    pub fn load(profile: &Profile) -> Circle {
        fs::read(profile.dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        fs::write(profile.dir.join(FILE), serde_json::to_vec(self)?)?;
        Ok(())
    }

    /// Muda quando é preciso publicar de novo. Vazio = ninguém convidado, como
    /// nos compartilhamentos que já existiam.
    pub fn signature(&self) -> String {
        if self.members.is_empty() && self.applied.is_empty() {
            return String::new();
        }
        sha256(&serde_json::to_vec(self).unwrap_or_default())
    }

    pub fn applied_for(&self, friend: &str) -> Vec<String> {
        let theirs = self.applied.iter().filter(|(from, _)| from == friend);
        theirs.map(|(_, id)| id.clone()).collect()
    }

    pub fn accept(&mut self, from: &str, id: &str) {
        self.applied.push((from.into(), id.into()));
        while self.applied_for(from).len() > KEEP_APPLIED {
            if let Some(oldest) = self.applied.iter().position(|(f, _)| f == from) {
                self.applied.remove(oldest);
            }
        }
    }
}

/// Uma mudança grande ("Atualizar tudo") vira vários pedidos.
pub(crate) fn split(slot: &str, add: Vec<PackMod>, remove: Vec<String>) -> Vec<Change> {
    let new = || Change {
        id: hex_encode(&random_bytes::<16>()),
        slot: slot.into(),
        ..Change::default()
    };
    let mut changes = Vec::new();
    let mut current = new();
    for name in remove {
        if current.add.len() + current.remove.len() == MAX_CHANGE {
            changes.push(std::mem::replace(&mut current, new()));
        }
        current.remove.push(name);
    }
    for wanted in add {
        if current.add.len() + current.remove.len() == MAX_CHANGE {
            changes.push(std::mem::replace(&mut current, new()));
        }
        current.add.push(wanted);
    }
    changes.push(current);
    changes
}

/// O modpack do dono com os pedidos que ele ainda não respondeu.
pub(crate) fn overlay(pack: &mut Pack, pending: &[Change]) {
    for change in pending {
        pack.mods.retain(|m| !change.remove.contains(&m.full_name));
        for wanted in &change.add {
            match pack.mods.iter_mut().find(|m| m.full_name == wanted.full_name) {
                Some(have) => *have = wanted.clone(),
                None => pack.mods.push(wanted.clone()),
            }
        }
    }
}

/// Um mod do perfil como vai num pedido. O resumo do `.zip` entra no envio.
pub fn wanted(m: &InstalledMod) -> PackMod {
    PackMod {
        full_name: m.full_name.clone(),
        version: m.version.clone(),
        enabled: true,
        local: m.local,
        description: m.description.clone(),
        icon: m.icon.clone(),
        dependencies: m.dependencies.clone(),
        hash: String::new(),
    }
}

/// O que entrou ou mudou de versão entre duas listas, para montar o pedido.
pub fn added(before: &[InstalledMod], after: &[InstalledMod]) -> Vec<PackMod> {
    after
        .iter()
        .filter(|now| !now.local)
        .filter(|now| {
            !before
                .iter()
                .any(|old| old.full_name == now.full_name && old.version == now.version)
        })
        .map(wanted)
        .collect()
}

/// O que um pedido mudou no perfil do dono.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Applied {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Não estão na lista da Thunderstore deste PC.
    pub missing: Vec<String>,
}

/// Aplica no perfil do dono. Dos mods da Thunderstore, descrição, ícone e
/// arquivos vêm da Thunderstore, nunca do que o convidado mandou. `files` são
/// os `.zip` buscados no PC dele.
pub fn apply(
    env: &InstallEnv,
    index: &Index,
    profile: &mut Profile,
    change: &Change,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Applied> {
    let mut applied = Applied::default();
    for name in &change.remove {
        if profile.find(name).is_some() {
            manager::uninstall(profile, name)?;
            applied.removed.push(name.clone());
        }
    }
    let wants: Vec<Want> = change
        .add
        .iter()
        .filter(|m| !m.local)
        .map(|m| Want {
            full_name: m.full_name.clone(),
            version: Some(m.version.clone()),
        })
        .collect();
    if !wants.is_empty() {
        let before = profile.mods.clone();
        let outcome = manager::install(env, index, profile, &wants, &|_, _, _| {})?;
        applied.added = added(&before, &profile.mods)
            .into_iter()
            .map(|m| m.full_name)
            .collect();
        applied.missing = outcome.missing;
    }
    for asked in change.add.iter().filter(|m| m.local) {
        // O arquivo tem que ser o do pedido, com o nome que ele diz ter.
        let zip = files.get(&asked.full_name).filter(|zip| {
            sha256(zip) == asked.hash
                && env.catalog.loader_root(&asked.full_name).is_none()
                && manager::local_name(zip).is_ok_and(|name| name == asked.full_name)
        });
        match zip {
            Some(zip) => {
                applied.added.push(manager::install_local(env, profile, zip)?);
            }
            None => applied.missing.push(asked.full_name.clone()),
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(name: &str, version: &str) -> PackMod {
        PackMod {
            full_name: name.into(),
            version: version.into(),
            enabled: true,
            local: false,
            description: String::new(),
            icon: String::new(),
            dependencies: Vec::new(),
            hash: String::new(),
        }
    }

    fn change() -> Change {
        Change {
            id: "a".repeat(32),
            slot: "b".repeat(32),
            add: vec![wanted("A-Um", "1.0.0")],
            ..Change::default()
        }
    }

    #[test]
    fn pedido_de_fora_nao_vira_caminho_nem_arquivo_sem_resumo() {
        assert!(change().valid());
        let mut empty = change();
        empty.add.clear();
        assert!(!empty.valid(), "vazio");
        let mut path = change();
        path.remove = vec!["..\\A-Um".into()];
        assert!(!path.valid(), "nome com caminho");
        let mut local = change();
        local.add[0].local = true;
        assert!(!local.valid(), "arquivo sem resumo não dá para conferir");
        local.add[0].hash = "c".repeat(64);
        assert!(local.valid(), "arquivo do PC do convidado, com resumo");
        local.add[0].full_name = "..\\A-Um".into();
        assert!(!local.valid(), "nome com caminho");
        let mut version = change();
        version.add[0].version = "1.0/../x".into();
        assert!(!version.valid(), "versão estranha");
        let mut huge = change();
        huge.add = (0..61).map(|_| wanted("A-Um", "1.0.0")).collect();
        assert!(!huge.valid(), "grande demais");
    }

    #[test]
    fn pedido_sem_resposta_e_mandado_de_novo_depois_de_um_tempo() {
        let mut asked = change();
        assert!(asked.due(1), "ainda não saiu");
        asked.sent_ms = 1000;
        assert!(!asked.due(1000 + RESEND_MS));
        assert!(asked.due(1001 + RESEND_MS));
    }

    #[test]
    fn lembra_so_os_ultimos_pedidos_de_cada_um() {
        let mut circle = Circle::default();
        circle.accept("outra", "fica");
        for n in 0..25 {
            circle.accept("eu", &n.to_string());
        }
        let mine = circle.applied_for("eu");
        assert_eq!(mine.len(), KEEP_APPLIED);
        assert_eq!(mine.last().map(String::as_str), Some("24"));
        assert_eq!(circle.applied_for("outra"), ["fica"]);
    }
}
