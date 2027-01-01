//! Perfis: uma pasta por perfil, com os arquivos dos mods e um `mods.json`.

use crate::paths::clean_profile_name;
use crate::store::split_dependency;
use crate::sync::Follow;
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
    /// A pessoa escolheu uma versão antiga: atualizações não mexem nela.
    #[serde(default)]
    pub held: bool,
}

/// O que falta para um mod ligado funcionar, pelos nomes.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Broken {
    /// Não estão no perfil.
    pub missing: Vec<String>,
    /// Estão no perfil, desligados.
    pub disabled: Vec<String>,
}

/// Olha só o que o mod pede direto: o resto aparece no próprio dependente.
pub fn broken_dependencies(mods: &[InstalledMod], of: &InstalledMod) -> Broken {
    let mut broken = Broken::default();
    if !of.enabled {
        return broken;
    }
    for (name, _) in of.dependencies.iter().filter_map(|d| split_dependency(d)) {
        match mods.iter().find(|m| m.full_name == name) {
            None => broken.missing.push(name.to_string()),
            Some(found) if !found.enabled => broken.disabled.push(name.to_string()),
            Some(_) => {}
        }
    }
    broken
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

    /// Muda o nome (e a pasta). Devolve o nome que ficou.
    pub fn rename(data: &Path, game_id: &str, name: &str, to: &str) -> Result<String> {
        let profile = Profile::open(data, game_id, name)?;
        let to = clean_profile_name(to).ok_or_else(|| anyhow!("nome de perfil inválido"))?;
        let dir = profiles_dir(data, game_id).join(&to);
        // No Windows, mudar só as maiúsculas cai na própria pasta.
        if dir.exists() && to.to_lowercase() != name.to_lowercase() {
            bail!("já existe um perfil chamado {to}");
        }
        fs::rename(&profile.dir, dir).context("não deu para renomear; feche o que estiver usando a pasta")?;
        Ok(to)
    }

    pub fn delete(data: &Path, game_id: &str, name: &str) -> Result<()> {
        let profile = Profile::open(data, game_id, name)?;
        fs::remove_dir_all(profile.dir)?;
        Ok(())
    }

    /// Cópia independente: mesmos mods e configurações, sem seguir ninguém.
    pub fn duplicate(data: &Path, game_id: &str, name: &str, new_name: &str) -> Result<Profile> {
        let source = Profile::open(data, game_id, name)?;
        let mut copy = Profile::create_unique(data, game_id, new_name)?;
        let done = copy_dir(&source.dir, &copy.dir).and_then(|()| {
            if Follow::load(&copy).is_some() {
                Follow::stop(&copy)?;
            }
            // A versão estável e os convites são do original.
            for name in [crate::pack::STABLE, crate::community::FILE] {
                let file = copy.dir.join(name);
                if file.exists() {
                    fs::remove_file(file)?;
                }
            }
            Ok(())
        });
        if let Err(error) = done {
            // Meia cópia não serve para nada.
            let _ = fs::remove_dir_all(&copy.dir);
            return Err(error);
        }
        copy.mods = source.mods;
        Ok(copy)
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

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copia_leva_tudo_menos_o_vinculo() {
        let tmp = tempfile::tempdir().unwrap();
        let mut original = Profile::create(tmp.path(), "REPO", "Turma (de Ana)").unwrap();
        original.mods.push(InstalledMod {
            full_name: "A-Um".into(),
            version: "1.0.0".into(),
            enabled: true,
            ..InstalledMod::default()
        });
        original.save().unwrap();
        let files = ["BepInEx/plugins/A-Um/mod.dll", "BepInEx/config/jogo.cfg", "_local/x.zip"];
        for file in files {
            let path = original.dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        Follow::default().save(&original).unwrap();

        let copy = Profile::duplicate(tmp.path(), "REPO", "Turma (de Ana)", "Turma").unwrap();
        assert_eq!(copy.name, "Turma");
        assert_eq!(copy.mods.len(), 1);
        for file in files {
            assert_eq!(fs::read_to_string(copy.dir.join(file)).unwrap(), file);
        }
        assert!(Follow::load(&copy).is_none(), "a cópia não segue ninguém");
        assert!(Follow::load(&original).is_some(), "o original continua seguindo");

        let again = Profile::duplicate(tmp.path(), "REPO", "Turma (de Ana)", "Turma").unwrap();
        assert_eq!(again.name, "Turma (2)");
    }

    #[test]
    fn renomear_leva_a_pasta_e_nao_sobrescreve() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        Profile::create(data, "REPO", "Turma").unwrap();
        Profile::create(data, "REPO", "Solo").unwrap();
        assert_eq!(Profile::rename(data, "REPO", "Turma", "  Sexta  ").unwrap(), "Sexta");
        assert_eq!(list(data, "REPO"), ["Sexta", "Solo"]);
        assert!(Profile::rename(data, "REPO", "Sexta", "solo").is_err(), "já existe");
        assert!(Profile::rename(data, "REPO", "Sexta", "///").is_err(), "nome vazio");
        assert!(Profile::rename(data, "REPO", "Sumido", "Outro").is_err());
        // Só as maiúsculas mudam: é a mesma pasta.
        assert_eq!(Profile::rename(data, "REPO", "Sexta", "SEXTA").unwrap(), "SEXTA");
        assert_eq!(list(data, "REPO"), ["SEXTA", "Solo"]);
    }

    #[test]
    fn dependencia_faltando_ou_desligada_aparece_no_mod_ligado() {
        let installed = |name: &str, enabled: bool, deps: &[&str]| InstalledMod {
            full_name: name.into(),
            enabled,
            dependencies: deps.iter().map(|d| d.to_string()).collect(),
            ..InstalledMod::default()
        };
        let mods = [
            installed("A-Base", false, &[]),
            installed("B-Usa", true, &["A-Base-1.0.0", "C-Sumiu-2.0.0"]),
            installed("D-Parado", false, &["C-Sumiu-2.0.0"]),
            installed("E-Certo", true, &["B-Usa-1.0.0"]),
        ];
        let broken = broken_dependencies(&mods, &mods[1]);
        assert_eq!(broken.missing, ["C-Sumiu"]);
        assert_eq!(broken.disabled, ["A-Base"]);
        assert_eq!(broken_dependencies(&mods, &mods[2]), Broken::default(), "desligado não reclama");
        assert_eq!(broken_dependencies(&mods, &mods[3]), Broken::default(), "o que ele pede está ligado");
    }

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
