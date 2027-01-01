//! Modpack comunitário: amigos convidados põem, tiram, ligam e desligam mods e
//! mudam opções.
//!
//! O modpack continua sendo do dono, e só o PC dele publica. Quem foi
//! convidado muda o próprio perfil e manda o pedido; o PC do dono aplica e
//! publica de novo. Enquanto o dono não responde, o pedido continua valendo no
//! perfil de quem pediu.

use crate::config;
use crate::link::sha256;
use crate::manager::{self, InstallEnv};
use crate::pack::{is_config_path, Pack, PackMod};
use crate::paths::{is_package_name, join};
use crate::profile::{InstalledMod, Profile};
use crate::store::{Index, Want};
use anyhow::{bail, Context, Result};
use modlink_proto::{hex_encode, random_bytes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

/// Fica no perfil do dono; não vai junto em cópias.
pub(crate) const FILE: &str = "community.json";
/// Mods num pedido só: um mod com todas as dependências cabe com folga.
const MAX_CHANGE: usize = 60;
/// Cifrado e em base64, um pedido tem que caber numa mensagem da caixa.
const MAX_CHANGE_BYTES: usize = 8 * 1024;
/// Há mods com listas compridas numa opção só.
const MAX_VALUE: usize = 4000;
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
    pub configs: Vec<Setting>,
    pub toggles: Vec<Toggle>,
    /// Quando foi mandado por último; 0 = ainda não saiu.
    pub sent_ms: u64,
}

/// Um mod que o convidado ligou ou desligou.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Toggle {
    pub full_name: String,
    pub enabled: bool,
}

/// Uma opção de um `.cfg` que o convidado mudou.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    /// Relativo ao perfil.
    pub path: String,
    pub section: String,
    pub key: String,
    pub value: String,
}

impl Setting {
    /// Só muda um valor: nada que crie outra linha, outra seção ou outro arquivo.
    pub fn valid(&self) -> bool {
        let line = |text: &str, max: usize| {
            text.len() <= max && !text.chars().any(|c| c.is_control() && c != '\t')
        };
        let name = |text: &str| !text.trim().is_empty() && line(text, 200);
        self.path.len() <= 200
            && is_config_path(&self.path)
            && self.path.to_lowercase().ends_with(".cfg")
            && name(&self.section)
            && name(&self.key)
            && !self.key.contains('=')
            && !self.key.starts_with(['#', '['])
            && line(&self.value, MAX_VALUE)
    }

    pub(crate) fn same(&self, other: &Setting) -> bool {
        self.path == other.path && self.section == other.section && self.key == other.key
    }
}

impl Change {
    /// O que se aceita de outro PC: nomes e versões que não viram caminho de
    /// arquivo, e o resumo do `.zip` quando o mod não vem da Thunderstore.
    pub fn valid(&self) -> bool {
        let hex = |text: &str| text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit());
        let version = |v: &str| {
            !v.is_empty() && v.len() <= 32 && v.chars().all(|c| c.is_ascii_digit() || c == '.')
        };
        let size = self.add.len() + self.remove.len() + self.configs.len() + self.toggles.len();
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
            && self.configs.iter().all(Setting::valid)
            && self.toggles.iter().all(|t| is_package_name(&t.full_name))
    }

    /// Tira os `.zip` escolhidos. O que vem da Thunderstore fica.
    pub(crate) fn drop_files(&mut self, which: impl Fn(&str) -> bool) {
        self.add.retain(|m| !(m.local && which(&m.full_name)));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.add.is_empty()
            && self.remove.is_empty()
            && self.configs.is_empty()
            && self.toggles.is_empty()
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
        // O sufixo faz publicar de novo o que saiu antes de o convidado poder
        // ligar e desligar mods.
        format!("{}:toggle", sha256(&serde_json::to_vec(self).unwrap_or_default()))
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

pub(crate) fn split_settings(slot: &str, settings: Vec<Setting>) -> Vec<Change> {
    let new = || Change {
        id: hex_encode(&random_bytes::<16>()),
        slot: slot.into(),
        ..Change::default()
    };
    let mut changes = Vec::new();
    let (mut current, mut bytes) = (new(), 0);
    for setting in settings {
        let size = serde_json::to_vec(&setting).map_or(0, |json| json.len() + 1);
        let full = current.configs.len() == MAX_CHANGE || bytes + size > MAX_CHANGE_BYTES;
        if full && !current.configs.is_empty() {
            changes.push(std::mem::replace(&mut current, new()));
            bytes = 0;
        }
        bytes += size;
        current.configs.push(setting);
    }
    changes.push(current);
    changes
}

pub(crate) fn split_toggles(slot: &str, toggles: Vec<Toggle>) -> Vec<Change> {
    let part = |toggles: &[Toggle]| Change {
        id: hex_encode(&random_bytes::<16>()),
        slot: slot.into(),
        toggles: toggles.to_vec(),
        ..Change::default()
    };
    toggles.chunks(MAX_CHANGE).map(part).collect()
}

/// O modpack do dono com os pedidos que ele ainda não respondeu.
pub(crate) fn overlay(pack: &mut Pack, pending: &[Change]) {
    for change in pending {
        pack.mods.retain(|m| !change.remove.contains(&m.full_name));
        for wanted in &change.add {
            match pack.mods.iter_mut().find(|m| m.full_name == wanted.full_name) {
                // Trocar a versão não religa o que estava desligado.
                Some(have) => {
                    *have = PackMod {
                        enabled: have.enabled,
                        ..wanted.clone()
                    }
                }
                None => pack.mods.push(wanted.clone()),
            }
        }
        for toggle in &change.toggles {
            if let Some(have) = pack.mods.iter_mut().find(|m| m.full_name == toggle.full_name) {
                have.enabled = toggle.enabled;
            }
        }
        for setting in &change.configs {
            // Sem o arquivo no modpack, a sincronização não mexe no daqui.
            let Some(file) = pack.configs.iter_mut().find(|f| f.path == setting.path) else {
                continue;
            };
            let Some(text) = file.bytes().ok().and_then(|b| String::from_utf8(b).ok()) else {
                continue;
            };
            let text = config::put(&text, &setting.section, &setting.key, &setting.value);
            file.set_bytes(text.as_bytes());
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
    /// Opções mudadas, como "arquivo: opção".
    pub settings: Vec<String>,
    /// Mods religados e desligados.
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

fn write_setting(profile: &Profile, setting: &Setting) -> Result<()> {
    let target = join(&profile.dir, &setting.path).context("caminho inválido")?;
    // Quem ainda não abriu o jogo com o mod não tem o arquivo: o BepInEx o
    // completa depois, mantendo o valor.
    let current = match fs::read_to_string(&target) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    if current.len() as u64 > config::MAX_EDIT {
        bail!("arquivo grande demais");
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        target,
        config::put(&current, &setting.section, &setting.key, &setting.value),
    )?;
    Ok(())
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
    for toggle in &change.toggles {
        let now = profile.find(&toggle.full_name).map(|m| m.enabled);
        if now.is_none_or(|on| on == toggle.enabled) {
            continue;
        }
        manager::set_enabled(profile, &toggle.full_name, toggle.enabled)?;
        let list = if toggle.enabled {
            &mut applied.enabled
        } else {
            &mut applied.disabled
        };
        list.push(toggle.full_name.clone());
    }
    // Depois dos mods, que podem trazer os próprios arquivos.
    for setting in &change.configs {
        let file = setting.path.rsplit('/').next().unwrap_or(&setting.path);
        let label = format!("{}: {}", file.trim_end_matches(".cfg"), setting.key);
        match write_setting(profile, setting) {
            Ok(()) => applied.settings.push(label),
            Err(_) => applied.missing.push(label),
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

    fn setting(key: &str, value: &str) -> Setting {
        Setting {
            path: "BepInEx/config/jogo.cfg".into(),
            section: "Geral".into(),
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn configuracao_de_fora_so_mexe_em_opcao_de_cfg() {
        let mut only = change();
        only.add.clear();
        only.configs = vec![setting("Vida", "500")];
        assert!(only.valid());
        for bad in [
            "BepInEx/plugins/a.cfg",
            "BepInEx/config/../../a.cfg",
            "BepInEx/config/a.json",
            "BepInEx/config/a.dll",
        ] {
            only.configs[0].path = bad.into();
            assert!(!only.valid(), "{bad}");
        }
        for (key, value) in [("", "1"), ("a=b", "1"), ("#a", "1"), ("[a]", "1"), ("a", "1\n[x]")] {
            only.configs = vec![setting(key, value)];
            assert!(!only.valid(), "{key:?} {value:?}");
        }
        only.configs = vec![setting("Vida", &"9".repeat(4001))];
        assert!(!only.valid(), "valor grande demais");
    }

    #[test]
    fn ligar_e_desligar_de_fora_so_aceita_nome_de_pacote() {
        let mut only = change();
        only.add.clear();
        only.toggles = vec![Toggle {
            full_name: "A-Um".into(),
            enabled: false,
        }];
        assert!(only.valid());
        only.toggles[0].full_name = "..\\A-Um".into();
        assert!(!only.valid(), "nome com caminho");
    }

    #[test]
    fn muitas_configuracoes_viram_pedidos_que_cabem_na_caixa() {
        let many = (0..80).map(|n| setting(&format!("Opcao{n}"), &"x".repeat(1000))).collect();
        let changes = split_settings(&"b".repeat(32), many);
        assert_eq!(changes.iter().map(|c| c.configs.len()).sum::<usize>(), 80);
        for change in &changes {
            assert!(change.valid());
            assert!(serde_json::to_vec(change).unwrap().len() <= 10 * 1024);
        }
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
