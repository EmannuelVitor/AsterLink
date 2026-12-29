//! Perfis: uma pasta por perfil, com os arquivos dos mods e um `mods.json`.

use crate::paths::clean_profile_name;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "mods.json";
pub const LOCAL_DIR: &str = "_local";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledMod {
    pub full_name: String,
    pub version: String,
    pub enabled: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// Arquivos que este mod colocou no perfil, relativos a ele.
    #[serde(default)]
    pub files: Vec<String>,
    /// Instalado de um .zip, fora da Thunderstore.
    #[serde(default)]
    pub local: bool,
}

#[derive(Debug)]
pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
    pub mods: Vec<InstalledMod>,
}

/// `<dados>/games/<jogo>/profiles`
pub fn profiles_dir(data: &Path, game_id: &str) -> PathBuf {
    data.join("games").join(game_id).join("profiles")
}

pub fn list(data: &Path, game_id: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(profiles_dir(data, game_id))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(MANIFEST).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

impl Profile {
    pub fn create(data: &Path, game_id: &str, name: &str) -> Result<Profile> {
        let name = clean_profile_name(name).ok_or_else(|| anyhow!("nome de perfil inválido"))?;
        let dir = profiles_dir(data, game_id).join(&name);
        if dir.exists() {
            bail!("já existe um perfil chamado {name}");
        }
        fs::create_dir_all(&dir)?;
        let profile = Profile {
            name,
            dir,
            mods: Vec::new(),
        };
        profile.save()?;
        Ok(profile)
    }

    /// Cria um perfil novo sem sobrescrever: acrescenta (2), (3)... se preciso.
    pub fn create_unique(data: &Path, game_id: &str, name: &str) -> Result<Profile> {
        let base = clean_profile_name(name).unwrap_or_else(|| "Recebido".into());
        let taken = |n: &str| profiles_dir(data, game_id).join(n).exists();
        let mut candidate = base.clone();
        let mut counter = 2;
        while taken(&candidate) {
            candidate = format!("{base} ({counter})");
            counter += 1;
        }
        Profile::create(data, game_id, &candidate)
    }

    pub fn open(data: &Path, game_id: &str, name: &str) -> Result<Profile> {
        let clean = clean_profile_name(name).filter(|c| c == name);
        let name = clean.ok_or_else(|| anyhow!("nome de perfil inválido"))?;
        let dir = profiles_dir(data, game_id).join(&name);
        let text = fs::read_to_string(dir.join(MANIFEST))
            .with_context(|| format!("perfil {name} não encontrado"))?;
        let mods = serde_json::from_str(&text).context("mods.json corrompido")?;
        Ok(Profile { name, dir, mods })
    }

    pub fn delete(data: &Path, game_id: &str, name: &str) -> Result<()> {
        let profile = Profile::open(data, game_id, name)?;
        fs::remove_dir_all(profile.dir)?;
        Ok(())
    }

    /// Grava em um arquivo temporário e troca, para não corromper se o app fechar.
    pub fn save(&self) -> Result<()> {
        let temporary = self.dir.join("mods.json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(&self.mods)?)?;
        fs::rename(temporary, self.dir.join(MANIFEST))?;
        Ok(())
    }

    pub fn find(&self, full_name: &str) -> Option<&InstalledMod> {
        self.mods.iter().find(|m| m.full_name == full_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_list_delete() {
        let tmp = tempfile::tempdir().unwrap();
        Profile::create(tmp.path(), "REPO", "Turma").unwrap();
        assert!(Profile::create(tmp.path(), "REPO", "Turma").is_err());
        assert_eq!(Profile::create_unique(tmp.path(), "REPO", "Turma").unwrap().name, "Turma (2)");
        assert_eq!(list(tmp.path(), "REPO"), ["Turma", "Turma (2)"]);
        assert!(Profile::open(tmp.path(), "REPO", "../Turma").is_err());
        Profile::delete(tmp.path(), "REPO", "Turma").unwrap();
        assert_eq!(list(tmp.path(), "REPO"), ["Turma (2)"]);
    }
}
