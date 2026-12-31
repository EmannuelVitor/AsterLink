//! O modpack que um PC mostra aos amigos.

use crate::link::sha256;
use crate::manager;
use crate::paths::{clean_profile_name, is_package_name, safe_relative};
use crate::profile::Profile;
use anyhow::{bail, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fs;

const MAX_MODS: usize = 2000;
pub const MAX_PACK_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;
/// A última versão estável, guardada dentro do perfil.
pub(crate) const STABLE: &str = "stable.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackMod {
    pub full_name: String,
    pub version: String,
    pub enabled: bool,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// SHA-256 do zip, só para mods locais.
    #[serde(default)]
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackFile {
    pub path: String,
    pub data: String,
}

impl PackFile {
    pub fn bytes(&self) -> Result<Vec<u8>> {
        Ok(BASE64.decode(&self.data)?)
    }

    pub(crate) fn set_bytes(&mut self, bytes: &[u8]) {
        self.data = BASE64.encode(bytes);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pack {
    pub game_id: String,
    pub profile: String,
    pub mods: Vec<PackMod>,
    #[serde(default)]
    pub configs: Vec<PackFile>,
}

/// Guarda como o perfil está agora, com o jogo fechado. Com o jogo aberto ele
/// pode estar regravando as configurações: aí quem vai para os amigos é esta.
pub fn remember(game_id: &str, profile: &Profile) -> Result<()> {
    Pack::from_profile(game_id, profile)?.keep(profile)
}

/// Só arquivos de texto de configuração do BepInEx podem vir de outra pessoa.
pub fn is_config_path(path: &str) -> bool {
    let Some(clean) = safe_relative(path) else {
        return false;
    };
    let lower = clean.to_lowercase();
    lower.starts_with("bepinex/config/")
        && [".cfg", ".txt", ".json", ".toml", ".yml", ".yaml", ".ini", ".xml", ".csv"]
            .iter()
            .any(|ext| lower.ends_with(ext))
}

impl Pack {
    pub fn from_profile(game_id: &str, profile: &Profile) -> Result<Pack> {
        let mods = profile
            .mods
            .iter()
            .map(|m| {
                let hash = if m.local {
                    sha256(&manager::local_zip(profile, &m.full_name)?)
                } else {
                    String::new()
                };
                Ok(PackMod {
                    full_name: m.full_name.clone(),
                    version: m.version.clone(),
                    enabled: m.enabled,
                    local: m.local,
                    description: m.description.clone(),
                    icon: m.icon.clone(),
                    dependencies: m.dependencies.clone(),
                    hash,
                })
            })
            .collect::<Result<_>>()?;
        let configs = manager::collect_configs(profile)
            .0
            .into_iter()
            .map(|(path, bytes)| PackFile {
                path,
                data: BASE64.encode(bytes),
            })
            .collect();
        Ok(Pack {
            game_id: game_id.to_string(),
            profile: profile.name.clone(),
            mods,
            configs,
        })
    }

    pub(crate) fn keep(&self, profile: &Profile) -> Result<()> {
        let file = profile.dir.join(STABLE);
        let bytes = serde_json::to_vec(self)?;
        if fs::read(&file).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        let temporary = file.with_extension("tmp");
        fs::write(&temporary, bytes)?;
        fs::rename(temporary, file)?;
        Ok(())
    }

    pub(crate) fn stable(profile: &Profile) -> Option<Pack> {
        let bytes = fs::read(profile.dir.join(STABLE)).ok()?;
        let mut pack: Pack = serde_json::from_slice(&bytes).ok()?;
        pack.profile = profile.name.clone();
        Some(pack)
    }

    /// Muda sempre que algo que o amigo precisa copiar muda.
    pub fn revision(&self) -> String {
        sha256(&serde_json::to_vec(self).unwrap_or_default())
    }

    /// Tudo que chega de outro PC passa por aqui.
    pub fn validate(&self) -> Result<()> {
        if self.mods.len() > MAX_MODS || self.configs.len() > MAX_MODS {
            bail!("modpack grande demais");
        }
        if clean_profile_name(&self.profile).is_none()
            || !self.game_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("nome de jogo ou perfil inválido");
        }
        for m in &self.mods {
            let version_ok = !m.version.is_empty()
                && m.version.len() <= 32
                && m.version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
            if !is_package_name(&m.full_name) || !version_ok {
                bail!("mod inválido no modpack: {}", m.full_name);
            }
        }
        if let Some(bad) = self.configs.iter().find(|c| !is_config_path(&c.path)) {
            bail!("arquivo não permitido no modpack: {}", bad.path);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_anything_outside_the_config_folder() {
        let mut pack = Pack {
            game_id: "REPO".into(),
            profile: "p".into(),
            mods: Vec::new(),
            configs: vec![PackFile {
                path: "BepInEx/config/a.cfg".into(),
                data: String::new(),
            }],
        };
        pack.validate().unwrap();
        for bad in [
            "BepInEx/plugins/a.dll",
            "BepInEx/config/a.dll",
            "BepInEx/config/../plugins/a.cfg",
            "winhttp.dll",
        ] {
            pack.configs[0].path = bad.into();
            assert!(pack.validate().is_err(), "{bad}");
        }
    }
}
