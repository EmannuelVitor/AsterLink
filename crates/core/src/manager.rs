//! Instalar, remover, ligar e desligar mods em um perfil.

use crate::catalog::{Catalog, Game};
use crate::http::Fetch;
use crate::install::{plan_loader, plan_mod, read_zip};
use crate::paths::{is_package_name, join};
use crate::profile::{InstalledMod, Profile, LOCAL_DIR};
use crate::store::{Index, Want};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const DISABLED_SUFFIX: &str = ".old";

pub struct InstallEnv<'a> {
    pub catalog: &'a Catalog,
    pub game: &'a Game,
    pub fetch: &'a dyn Fetch,
    /// Onde os pacotes baixados ficam guardados.
    pub cache: PathBuf,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub installed: usize,
    /// Dependências ou mods que não existem mais na Thunderstore.
    pub missing: Vec<String>,
}

/// Instala os mods pedidos e suas dependências. `progress(feitos, total, nome)`.
pub fn install(
    ctx: &InstallEnv,
    index: &Index,
    profile: &mut Profile,
    wants: &[Want],
    progress: &dyn Fn(usize, usize, &str),
) -> Result<Outcome> {
    let resolution = index.resolve(wants);
    let requested: BTreeSet<&str> = wants.iter().map(|w| w.full_name.as_str()).collect();
    let pending: Vec<_> = resolution
        .install
        .iter()
        .filter(|(name, version)| {
            profile.find(name).is_none_or(|have| {
                if requested.contains(name.as_str()) {
                    have.version != *version
                } else {
                    // Dependência: só atualiza, nunca volta a versão. A que a
                    // pessoa prendeu fica como está.
                    !have.held && crate::store::version_key(version) > crate::store::version_key(&have.version)
                }
            })
        })
        .collect();

    let mut outcome = Outcome {
        missing: resolution.missing.clone(),
        ..Outcome::default()
    };
    for (done, (name, number)) in pending.iter().enumerate() {
        progress(done, pending.len(), name);
        let version = index
            .get(name)
            .and_then(|p| p.version(number))
            .ok_or_else(|| anyhow!("{name} sumiu da lista"))?;
        let zip = cached_download(ctx, name, number, &version.download_url)?;
        let record = InstalledMod {
            full_name: name.clone(),
            version: number.clone(),
            enabled: true,
            description: version.description.clone(),
            icon: version.icon.clone(),
            dependencies: version.dependencies.clone(),
            files: Vec::new(),
            local: false,
            held: false,
        };
        apply(ctx, profile, record, &zip)
            .with_context(|| format!("falha ao instalar {name}"))?;
        outcome.installed += 1;
    }
    Ok(outcome)
}

/// Instala a versão pedida de um mod (`None`: a mais nova). Uma versão antiga
/// fica presa, para "Atualizar tudo" não desfazer a escolha.
pub fn install_version(
    ctx: &InstallEnv,
    index: &Index,
    profile: &mut Profile,
    full_name: &str,
    version: Option<&str>,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<Outcome> {
    let want = Want {
        full_name: full_name.into(),
        version: version.map(Into::into),
    };
    let outcome = install(ctx, index, profile, &[want], progress)?;
    let latest = index.get(full_name).and_then(|p| p.latest());
    if let Some(installed) = profile.mods.iter_mut().find(|m| m.full_name == full_name) {
        installed.held = latest.is_some_and(|v| v.version_number != installed.version);
        profile.save()?;
    }
    Ok(outcome)
}

pub(crate) fn cached_download(ctx: &InstallEnv, name: &str, version: &str, url: &str) -> Result<Vec<u8>> {
    if !is_package_name(name) || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        bail!("nome ou versão de pacote inválidos: {name} {version}");
    }
    let file = ctx.cache.join(format!("{name}-{version}.zip"));
    if let Ok(bytes) = fs::read(&file) {
        return Ok(bytes);
    }
    let bytes = ctx.fetch.get(url)?;
    fs::create_dir_all(&ctx.cache)?;
    let partial = file.with_extension("part");
    fs::write(&partial, &bytes)?;
    fs::rename(partial, &file)?;
    Ok(bytes)
}

/// Coloca os arquivos do zip no perfil e registra no `mods.json`.
pub(crate) fn apply(ctx: &InstallEnv, profile: &mut Profile, mut record: InstalledMod, zip: &[u8]) -> Result<()> {
    let files = read_zip(zip)?;
    let names: Vec<String> = files.keys().cloned().collect();
    let plan = match ctx.catalog.loader_root(&record.full_name) {
        Some(root) => plan_loader(ctx.game, root, &names),
        None => plan_mod(ctx.game, &record.full_name, &names),
    };

    let was_enabled = profile.find(&record.full_name).map(|m| m.enabled);
    remove_files(profile, &record.full_name)?;

    for placement in &plan {
        let target = join(&profile.dir, &placement.target)
            .ok_or_else(|| anyhow!("caminho inválido: {}", placement.target))?;
        if placement.keep && target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, &files[&placement.source])?;
        if !placement.keep {
            record.files.push(placement.target.clone());
        }
    }

    let full_name = record.full_name.clone();
    profile.mods.retain(|m| m.full_name != full_name);
    profile.mods.push(record);
    profile.mods.sort_by_key(|m| m.full_name.to_lowercase());
    profile.save()?;
    if was_enabled == Some(false) {
        set_enabled(profile, &full_name, false)?;
    }
    Ok(())
}

/// `Autor-Nome` que o manifest.json de um zip local declara.
pub fn local_name(zip: &[u8]) -> Result<String> {
    Ok(local_record(zip)?.full_name)
}

fn local_record(zip: &[u8]) -> Result<InstalledMod> {
    let files = read_zip(zip)?;
    let manifest = files
        .get("manifest.json")
        .ok_or_else(|| anyhow!("o zip não tem manifest.json na raiz"))?;
    let manifest: serde_json::Value =
        serde_json::from_slice(manifest.strip_prefix(b"\xef\xbb\xbf").unwrap_or(manifest))
            .context("manifest.json inválido")?;
    let field = |key: &str| {
        manifest
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let owner = Some(field("author")).filter(|a| !a.is_empty());
    let full_name = format!(
        "{}-{}",
        owner.unwrap_or_else(|| "Local".into()).replace('-', "_"),
        field("name")
    );
    if field("name").is_empty() || !is_package_name(&full_name) {
        bail!("nome inválido no manifest.json");
    }
    Ok(InstalledMod {
        full_name,
        version: Some(field("version_number"))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "0.0.0".into()),
        enabled: true,
        description: field("description"),
        local: true,
        ..InstalledMod::default()
    })
}

/// Instala um `.zip` que não veio da Thunderstore.
pub fn install_local(ctx: &InstallEnv, profile: &mut Profile, zip: &[u8]) -> Result<String> {
    let record = local_record(zip)?;
    let full_name = record.full_name.clone();
    if ctx.catalog.loader_root(&full_name).is_some() {
        bail!("o carregador de mods só pode vir da Thunderstore");
    }
    apply(ctx, profile, record, zip)?;
    let store = profile.dir.join(LOCAL_DIR);
    fs::create_dir_all(&store)?;
    fs::write(store.join(format!("{full_name}.zip")), zip)?;
    Ok(full_name)
}

pub fn local_zip(profile: &Profile, full_name: &str) -> Result<Vec<u8>> {
    if !is_package_name(full_name) {
        bail!("nome inválido");
    }
    fs::read(profile.dir.join(LOCAL_DIR).join(format!("{full_name}.zip")))
        .with_context(|| format!("o arquivo de {full_name} não foi encontrado"))
}

pub fn uninstall(profile: &mut Profile, full_name: &str) -> Result<()> {
    if profile.find(full_name).is_none() {
        bail!("{full_name} não está instalado");
    }
    remove_files(profile, full_name)?;
    let _ = fs::remove_file(profile.dir.join(LOCAL_DIR).join(format!("{full_name}.zip")));
    profile.mods.retain(|m| m.full_name != full_name);
    profile.save()
}

fn remove_files(profile: &Profile, full_name: &str) -> Result<()> {
    let Some(installed) = profile.find(full_name) else {
        return Ok(());
    };
    for file in &installed.files {
        let Some(path) = join(&profile.dir, file) else {
            continue;
        };
        for candidate in [path.clone(), disabled(&path)] {
            match fs::remove_file(&candidate) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).context("não deu para apagar; o jogo está aberto?"),
            }
        }
        remove_empty_parents(&profile.dir, &path);
    }
    Ok(())
}

fn remove_empty_parents(root: &Path, path: &Path) {
    let mut current = path.parent();
    while let Some(dir) = current {
        // remove_dir só apaga pasta vazia.
        if dir == root || fs::remove_dir(dir).is_err() {
            break;
        }
        current = dir.parent();
    }
}

fn disabled(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(DISABLED_SUFFIX);
    PathBuf::from(name)
}

pub fn set_enabled(profile: &mut Profile, full_name: &str, enabled: bool) -> Result<()> {
    let installed = profile
        .mods
        .iter_mut()
        .find(|m| m.full_name == full_name)
        .ok_or_else(|| anyhow!("{full_name} não está instalado"))?;
    for file in &installed.files {
        let Some(path) = join(&profile.dir, file) else {
            continue;
        };
        let (from, to) = if enabled {
            (disabled(&path), path)
        } else {
            (path.clone(), disabled(&path))
        };
        if from.is_file() {
            fs::rename(&from, &to).context("não deu para renomear; o jogo está aberto?")?;
        }
    }
    installed.enabled = enabled;
    profile.save()
}

/// Perfil vindo de um código do r2modman.
pub struct Recipe {
    pub name: String,
    /// (`Autor-Nome`, versão, ligado) dos mods da Thunderstore.
    pub mods: Vec<(String, String, bool)>,
    pub configs: Vec<(String, Vec<u8>)>,
}

/// Cria um perfil novo a partir da receita. Se falhar, o perfil é apagado.
pub fn build_profile(
    ctx: &InstallEnv,
    index: &Index,
    data: &Path,
    recipe: &Recipe,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<(String, Outcome)> {
    let mut profile = Profile::create_unique(data, &ctx.game.id, &recipe.name)?;
    match fill_profile(ctx, index, &mut profile, recipe, progress) {
        Ok(outcome) => Ok((profile.name, outcome)),
        Err(error) => {
            let _ = fs::remove_dir_all(&profile.dir);
            Err(error)
        }
    }
}

fn fill_profile(
    ctx: &InstallEnv,
    index: &Index,
    profile: &mut Profile,
    recipe: &Recipe,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<Outcome> {
    let wants: Vec<Want> = recipe
        .mods
        .iter()
        .map(|(full_name, version, _)| Want {
            full_name: full_name.clone(),
            version: Some(version.clone()),
        })
        .collect();
    let outcome = install(ctx, index, profile, &wants, progress)?;

    for (full_name, _, enabled) in &recipe.mods {
        if !enabled && profile.find(full_name).is_some() {
            set_enabled(profile, full_name, false)?;
        }
    }
    // Depois dos mods, para as configurações recebidas valerem.
    for (path, bytes) in &recipe.configs {
        if !crate::pack::is_config_path(path) {
            continue;
        }
        let Some(target) = join(&profile.dir, path) else {
            continue;
        };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, bytes)?;
    }
    Ok(outcome)
}

/// Configurações do perfil que podem ser enviadas, e quantas ficaram de fora.
pub fn collect_configs(profile: &Profile) -> (Vec<(String, Vec<u8>)>, usize) {
    let mut found = Vec::new();
    let mut skipped = 0;
    let mut total = 0;
    let mut pending = vec![profile.dir.join("BepInEx").join("config")];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            // file_type não segue atalhos para fora do perfil.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Ok(relative) = path.strip_prefix(&profile.dir) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if !crate::pack::is_config_path(&relative) {
                continue;
            }
            match fs::read(&path) {
                Ok(bytes) if total + bytes.len() <= crate::pack::MAX_CONFIG_BYTES => {
                    total += bytes.len();
                    found.push((relative, bytes));
                }
                _ => skipped += 1,
            }
        }
    }
    found.sort();
    (found, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::tests::sample;
    use crate::install::tests::zip_of;
    use crate::store::tests::index;

    struct Fake;
    impl Fetch for Fake {
        fn get(&self, url: &str) -> Result<Vec<u8>> {
            Ok(if url.ends_with("BepInExPack") {
                zip_of(&[("BepInExPack/winhttp.dll", "w")])
            } else {
                zip_of(&[("plugins/a.dll", "a"), ("config/a.cfg", "c")])
            })
        }
    }

    #[test]
    fn install_disable_enable_uninstall() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = sample();
        let ctx = InstallEnv {
            catalog: &catalog,
            game: catalog.game("REPO").unwrap(),
            fetch: &Fake,
            cache: tmp.path().join("cache"),
        };
        let idx = index(&[
            ("Me-Mod", "1.0.0", &["BepInEx-BepInExPack-5.4.0"]),
            ("BepInEx-BepInExPack", "5.4.0", &[]),
        ]);
        let mut profile = Profile::create(tmp.path(), "REPO", "p").unwrap();
        let want = [Want {
            full_name: "Me-Mod".into(),
            version: None,
        }];
        let outcome = install(&ctx, &idx, &mut profile, &want, &|_, _, _| {}).unwrap();
        assert_eq!(outcome.installed, 2);
        let dll = profile.dir.join("BepInEx/plugins/Me-Mod/a.dll");
        let cfg = profile.dir.join("BepInEx/config/a.cfg");
        assert!(dll.is_file() && profile.dir.join("winhttp.dll").is_file());

        set_enabled(&mut profile, "Me-Mod", false).unwrap();
        assert!(!dll.exists() && disabled(&dll).is_file() && cfg.is_file());
        set_enabled(&mut profile, "Me-Mod", true).unwrap();
        assert!(dll.is_file());

        uninstall(&mut profile, "Me-Mod").unwrap();
        assert!(!dll.exists() && cfg.is_file(), "config deve ficar");
        assert!(!profile.dir.join("BepInEx/plugins/Me-Mod").exists());
        let reopened = Profile::open(tmp.path(), "REPO", "p").unwrap();
        assert_eq!(reopened.mods.len(), 1);
    }

    #[test]
    fn recipe_becomes_a_profile_or_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = sample();
        let ctx = InstallEnv {
            catalog: &catalog,
            game: catalog.game("REPO").unwrap(),
            fetch: &Fake,
            cache: tmp.path().join("cache"),
        };
        let idx = index(&[("Me-Mod", "1.0.0", &[])]);
        let mut recipe = Recipe {
            name: "Turma".into(),
            mods: vec![("Me-Mod".into(), "1.0.0".into(), false)],
            configs: vec![("BepInEx/config/a.cfg".into(), b"amigo".to_vec())],
        };
        let (name, _) = build_profile(&ctx, &idx, tmp.path(), &recipe, &|_, _, _| {}).unwrap();
        let profile = Profile::open(tmp.path(), "REPO", &name).unwrap();
        assert!(!profile.mods[0].enabled);
        assert_eq!(fs::read(profile.dir.join("BepInEx/config/a.cfg")).unwrap(), b"amigo");
        assert_eq!(collect_configs(&profile).0.len(), 1);

        recipe.name = "Quebrado".into();
        recipe.mods = vec![("Nao-existe".into(), "1.0.0".into(), true)];
        recipe.configs = vec![("BepInEx/config".into(), Vec::new())];
        fs::write(tmp.path().join("cache/Me-Mod-1.0.0.zip"), "nao e zip").unwrap();
        recipe.mods = vec![("Me-Mod".into(), "1.0.0".into(), true)];
        assert!(build_profile(&ctx, &idx, tmp.path(), &recipe, &|_, _, _| {}).is_err());
        assert_eq!(crate::profile::list(tmp.path(), "REPO"), ["Turma"]);
    }

    #[test]
    fn versao_escolhida_volta_e_fica_presa() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = sample();
        let ctx = InstallEnv {
            catalog: &catalog,
            game: catalog.game("REPO").unwrap(),
            fetch: &Fake,
            cache: tmp.path().join("cache"),
        };
        let mut idx = Index::default();
        idx.add_chunk(
            r#"[{"full_name":"Me-Mod","name":"Mod","owner":"Me","versions":[
            {"version_number":"2.0.0","download_url":"https://test/2"},
            {"version_number":"1.0.0","download_url":"https://test/1"}]},
            {"full_name":"Me-Outro","name":"Outro","owner":"Me","versions":[
            {"version_number":"1.0.0","dependencies":["Me-Mod-2.0.0"],"download_url":"https://test/o"}]}]"#,
        )
        .unwrap();
        let mut profile = Profile::create(tmp.path(), "REPO", "p").unwrap();
        let want = |name: &str, version: Option<&str>| Want {
            full_name: name.into(),
            version: version.map(Into::into),
        };
        let none = |_: usize, _: usize, _: &str| {};

        install_version(&ctx, &idx, &mut profile, "Me-Mod", Some("2.0.0"), &none).unwrap();
        assert!(!profile.find("Me-Mod").unwrap().held, "a mais nova não prende");
        install_version(&ctx, &idx, &mut profile, "Me-Mod", Some("1.0.0"), &none).unwrap();
        let held = profile.find("Me-Mod").unwrap();
        assert_eq!((held.version.as_str(), held.held), ("1.0.0", true));

        // Outro mod pede a nova como dependência: a escolha da pessoa vale mais.
        install(&ctx, &idx, &mut profile, &[want("Me-Outro", None)], &none).unwrap();
        assert_eq!(profile.find("Me-Mod").unwrap().version, "1.0.0");
        // A marca sobrevive a fechar o app.
        let mut profile = Profile::open(tmp.path(), "REPO", "p").unwrap();
        assert!(profile.find("Me-Mod").unwrap().held);
        // Pedir a mais nova solta.
        install_version(&ctx, &idx, &mut profile, "Me-Mod", None, &none).unwrap();
        let free = profile.find("Me-Mod").unwrap();
        assert_eq!((free.version.as_str(), free.held), ("2.0.0", false));
    }

    #[test]
    fn local_zip_needs_a_good_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = sample();
        let ctx = InstallEnv {
            catalog: &catalog,
            game: catalog.game("REPO").unwrap(),
            fetch: &Fake,
            cache: tmp.path().join("cache"),
        };
        let mut profile = Profile::create(tmp.path(), "REPO", "p").unwrap();
        let bad = zip_of(&[("manifest.json", r#"{"name":"../x"}"#)]);
        assert!(install_local(&ctx, &mut profile, &bad).is_err());
        let good = zip_of(&[
            ("manifest.json", r#"{"name":"Meu","version_number":"1.0.0"}"#),
            ("meu.dll", "x"),
        ]);
        assert_eq!(install_local(&ctx, &mut profile, &good).unwrap(), "Local-Meu");
        assert_eq!(local_zip(&profile, "Local-Meu").unwrap(), good);
    }
}
