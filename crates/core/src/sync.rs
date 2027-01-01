//! Deixar um perfil igual ao modpack de um amigo.

use crate::community::Change;
use crate::config;
use crate::manager::{self, InstallEnv};
use crate::pack::{Pack, PackMod};
use crate::paths::join;
use crate::profile::{InstalledMod, Profile};
use crate::store::Index;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;

const FILE: &str = "sync.json";

/// Guardado no perfil que segue um amigo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Follow {
    pub owner: String,
    pub owner_name: String,
    /// Nome do perfil no PC do dono.
    pub profile: String,
    /// Identificador do compartilhamento no servidor.
    #[serde(default)]
    pub slot: String,
    /// Número da última versão aplicada; uma menor é recusada.
    #[serde(default)]
    pub generation: u64,
    /// Vazia até a primeira sincronização completa.
    #[serde(default)]
    pub revision: String,
    /// Aceitar mods de fora da Thunderstore deste amigo.
    #[serde(default)]
    pub allow_local: bool,
    /// Pegar os arquivos direto do amigo quando ele tiver.
    #[serde(default)]
    pub from_friend: bool,
    #[serde(default)]
    pub skipped: Vec<String>,
    /// Sincronização automática desligada: só muda quando a pessoa pede.
    #[serde(default)]
    pub paused: bool,
    /// O dono me convidou a pôr e tirar mods.
    #[serde(default)]
    pub community: bool,
    /// Mudanças que fiz aqui e o dono ainda não respondeu.
    #[serde(default)]
    pub pending: Vec<Change>,
    /// Como convidado, posso mandar `.zip` ao dono.
    #[serde(default)]
    pub files: bool,
    /// O dono aceita que eu mude opções dos `.cfg`.
    #[serde(default)]
    pub settings: bool,
    /// O dono aceita que eu ligue e desligue mods.
    #[serde(default)]
    pub toggles: bool,
}

impl Follow {
    /// `asked`: a pessoa clicou em sincronizar.
    pub fn on_hold(&self, asked: bool) -> bool {
        self.paused && !asked
    }

    pub fn set_paused(profile: &Profile, paused: bool) -> Result<()> {
        let mut follow = Follow::load(profile).context("este perfil não segue ninguém")?;
        follow.paused = paused;
        follow.save(profile)
    }

    pub fn load(profile: &Profile) -> Option<Follow> {
        serde_json::from_slice(&fs::read(profile.dir.join(FILE)).ok()?).ok()
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        // Trocado de uma vez: quem atende um pedido lê isto em outra linha.
        let fresh = profile.dir.join(format!("{FILE}.tmp"));
        fs::write(&fresh, serde_json::to_vec_pretty(self)?)?;
        fs::rename(fresh, profile.dir.join(FILE))?;
        Ok(())
    }

    pub fn stop(profile: &Profile) -> Result<()> {
        fs::remove_file(profile.dir.join(FILE))?;
        Ok(())
    }
}

/// Arquivo de um mod pedido ao dono. `Ok(None)` = ele não tem.
pub type FromFriend<'a> = dyn Fn(&str) -> Result<Option<Vec<u8>>> + 'a;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub added: Vec<String>,
    /// Mudou de versão ou de conteúdo, ou foi ligado/desligado.
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub configs: usize,
    pub skipped: Vec<String>,
    pub from_friend: usize,
    pub from_store: usize,
    /// Mods que só o dono tem e que ainda não chegaram.
    pub pending: Vec<String>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty() && self.configs == 0
    }
}

/// Aplica o modpack ao perfil. Só grava a revisão se tudo der certo, para
/// tentar de novo depois em caso de falha.
pub fn apply(
    env: &InstallEnv,
    index: Option<&Index>,
    profile: &mut Profile,
    pack: &Pack,
    follow: &mut Follow,
    friend: &FromFriend,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<Report> {
    pack.validate()?;
    if pack.game_id != env.game.id {
        bail!("esse modpack é de outro jogo");
    }
    let mut report = Report::default();

    let extra: Vec<String> = profile
        .mods
        .iter()
        .filter(|have| !pack.mods.iter().any(|m| m.full_name == have.full_name))
        .map(|m| m.full_name.clone())
        .collect();
    for name in extra {
        manager::uninstall(profile, &name)?;
        report.removed.push(name);
    }

    for (done, wanted) in pack.mods.iter().enumerate() {
        progress(done, pack.mods.len(), &wanted.full_name);
        let have = profile.find(&wanted.full_name).cloned();
        let up_to_date = have.as_ref().is_some_and(|m| {
            m.version == wanted.version
                && m.local == wanted.local
                && (!wanted.local
                    || manager::local_zip(profile, &m.full_name)
                        .is_ok_and(|zip| crate::link::sha256(&zip) == wanted.hash))
        });

        if !up_to_date {
            if wanted.local {
                if !follow.allow_local {
                    report.skipped.push(wanted.full_name.clone());
                    continue;
                }
                // Sem o dono, o resto do modpack entra e este fica para depois.
                let Ok(Some(zip)) = friend(&wanted.full_name) else {
                    report.pending.push(wanted.full_name.clone());
                    continue;
                };
                install_local(env, profile, wanted, &zip)?;
                report.from_friend += 1;
            } else {
                let (zip, record, direct) = fetch(env, index, wanted, follow, friend)?;
                manager::apply(env, profile, record, &zip)
                    .with_context(|| format!("falha ao instalar {}", wanted.full_name))?;
                if direct {
                    report.from_friend += 1;
                } else {
                    report.from_store += 1;
                }
            }
        }

        let enabled = profile.find(&wanted.full_name).map(|m| m.enabled);
        let toggled = enabled.is_some_and(|e| e != wanted.enabled);
        if toggled {
            manager::set_enabled(profile, &wanted.full_name, wanted.enabled)?;
        }
        if have.is_none() {
            report.added.push(wanted.full_name.clone());
        } else if !up_to_date || toggled {
            report.changed.push(wanted.full_name.clone());
        }
    }

    for file in &pack.configs {
        let Some(target) = join(&profile.dir, &file.path) else {
            continue;
        };
        let bytes = file.bytes()?;
        if fs::read(&target).is_ok_and(|current| current == bytes) {
            continue;
        }
        // Num comunitário o dono pode ter só a opção que o convidado mudou: o
        // arquivo completo daqui já diz o mesmo e fica.
        if follow.community
            && file.path.to_lowercase().ends_with(".cfg")
            && fs::read_to_string(&target).is_ok_and(|current| config::covers(&current, &bytes))
        {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, bytes)?;
        report.configs += 1;
    }

    if report.pending.is_empty() {
        follow.revision = pack.revision();
    }
    follow.skipped = report.skipped.clone();
    follow.save(profile)?;
    Ok(report)
}

/// (zip, registro, veio do amigo)
fn fetch(
    env: &InstallEnv,
    index: Option<&Index>,
    wanted: &PackMod,
    follow: &Follow,
    friend: &FromFriend,
) -> Result<(Vec<u8>, InstalledMod, bool)> {
    let record = InstalledMod {
        full_name: wanted.full_name.clone(),
        version: wanted.version.clone(),
        enabled: true,
        description: wanted.description.clone(),
        icon: wanted.icon.clone(),
        dependencies: wanted.dependencies.clone(),
        files: Vec::new(),
        local: false,
        held: false,
    };
    let listed = index
        .and_then(|i| i.get(&wanted.full_name))
        .and_then(|p| p.version(&wanted.version));

    if follow.from_friend {
        // Uma falha aqui não impede: ainda há a Thunderstore.
        if let Ok(Some(zip)) = friend(&wanted.full_name) {
            // A Thunderstore não publica hash; o tamanho é o que dá para conferir.
            let size_ok = listed.is_none_or(|v| v.file_size == 0 || v.file_size == zip.len() as u64);
            if size_ok {
                return Ok((zip, record, true));
            }
        }
    }
    let version = listed.with_context(|| {
        format!(
            "{} {} não está na Thunderstore e o amigo não enviou",
            wanted.full_name, wanted.version
        )
    })?;
    let zip = manager::cached_download(env, &wanted.full_name, &wanted.version, &version.download_url)?;
    Ok((zip, record, false))
}

fn install_local(
    env: &InstallEnv,
    profile: &mut Profile,
    wanted: &PackMod,
    zip: &[u8],
) -> Result<()> {
    if crate::link::sha256(zip) != wanted.hash {
        bail!("{} chegou diferente do anunciado", wanted.full_name);
    }
    if manager::local_name(zip)? != wanted.full_name {
        bail!("o arquivo de {} tem outro nome por dentro", wanted.full_name);
    }
    manager::install_local(env, profile, zip)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_gravado_por_versao_antiga_continua_seguindo() {
        // Só o que a primeira versão gravava: o resto chegou depois.
        let old = r#"{"owner":"a","owner_name":"Ana","profile":"Turma"}"#;
        let follow: Follow = serde_json::from_str(old).expect("o perfil deixaria de seguir");
        assert!(!follow.community && !follow.settings);
    }
}
