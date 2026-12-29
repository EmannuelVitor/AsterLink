//! Preparar a pasta do jogo e abrir pela Steam.

use crate::catalog::Loader;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

/// Arquivos que o carregador precisa ter ao lado do executável do jogo.
const LINKED: [&str; 5] = [
    "winhttp.dll",
    "version.dll",
    "winmm.dll",
    "doorstop_config.ini",
    ".doorstop_version",
];

/// O perfil já tem o carregador de mods.
pub fn has_loader(profile_dir: &Path, loader: &Loader) -> bool {
    let proof = match loader {
        Loader::Lovely => &["version.dll", "winmm.dll"][..],
        _ => &["winhttp.dll"][..],
    };
    proof.iter().any(|f| profile_dir.join(f).is_file())
}

pub fn link(profile_dir: &Path, game_dir: &Path, loader: &Loader) -> Result<()> {
    if !has_loader(profile_dir, loader) {
        bail!(
            "o perfil ainda não tem o {}. Instale qualquer mod ou o próprio carregador.",
            loader.label()
        );
    }
    for name in LINKED {
        let source = profile_dir.join(name);
        if source.is_file() {
            fs::copy(&source, game_dir.join(name))
                .with_context(|| format!("não deu para copiar {name}; o jogo está aberto?"))?;
        }
    }
    Ok(())
}

fn doorstop_v4(dir: &Path) -> bool {
    fs::read_to_string(dir.join(".doorstop_version")).is_ok_and(|v| v.trim().starts_with('4'))
}

/// Argumentos passados ao jogo. `dir` é o perfil (com mods) ou a pasta do jogo (sem).
pub fn arguments(loader: &Loader, dir: &Path, modded: bool) -> Vec<String> {
    let text = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
    match (loader, modded) {
        (Loader::Lovely, true) => vec![
            "--mod-dir".into(),
            dir.join("mods").to_string_lossy().into_owned(),
        ],
        (Loader::Lovely, false) => text(&["--vanilla"]),
        (_, modded) => {
            let v4 = doorstop_v4(dir);
            let flag = if v4 { "--doorstop-enabled" } else { "--doorstop-enable" };
            if !modded {
                return text(&[flag, "false"]);
            }
            let target = if v4 { "--doorstop-target-assembly" } else { "--doorstop-target" };
            vec![
                flag.into(),
                "true".into(),
                target.into(),
                dir.join("BepInEx")
                    .join("core")
                    .join("BepInEx.Preloader.dll")
                    .to_string_lossy()
                    .into_owned(),
            ]
        }
    }
}

pub fn start(steam_root: &Path, appid: &str, args: &[String]) -> Result<()> {
    if !appid.chars().all(|c| c.is_ascii_digit()) {
        bail!("id da Steam inválido");
    }
    let mut all = vec!["-applaunch".to_string(), appid.to_string()];
    all.extend_from_slice(args);
    run(steam_root, &all)
}

/// Entrega à Steam um pedido de entrada feito por `party::join_link`.
pub fn join(steam_root: &Path, link: &str) -> Result<()> {
    if !link.starts_with("steam://joinlobby/") {
        bail!("endereço de sala inválido");
    }
    run(steam_root, &[link.to_string()])
}

fn run(steam_root: &Path, args: &[String]) -> Result<()> {
    // Para testar sem abrir jogo nenhum: anota o que iria para a Steam.
    if let Some(file) = std::env::var_os("MODLINK_DRY_LAUNCH") {
        let mut file = fs::OpenOptions::new().create(true).append(true).open(file)?;
        writeln!(file, "{}", args.join(" "))?;
        return Ok(());
    }
    let steam = steam_root.join("steam.exe");
    Command::new(&steam)
        .args(args)
        .spawn()
        .with_context(|| format!("não deu para abrir {}", steam.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_per_loader() {
        let tmp = tempfile::tempdir().unwrap();
        let v3 = arguments(&Loader::BepInEx, tmp.path(), true);
        assert_eq!(&v3[..3], ["--doorstop-enable", "true", "--doorstop-target"]);
        fs::write(tmp.path().join(".doorstop_version"), "4.3.0\n").unwrap();
        let v4 = arguments(&Loader::BepInEx, tmp.path(), true);
        assert_eq!(v4[2], "--doorstop-target-assembly");
        assert!(v4[3].ends_with("BepInEx.Preloader.dll"));
        assert_eq!(arguments(&Loader::BepInEx, tmp.path(), false), ["--doorstop-enabled", "false"]);
        assert_eq!(arguments(&Loader::Lovely, tmp.path(), true)[0], "--mod-dir");
        assert_eq!(arguments(&Loader::Lovely, tmp.path(), false), ["--vanilla"]);
    }

    #[test]
    fn link_requires_loader_and_copies_only_loader_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (profile, game) = (tmp.path().join("p"), tmp.path().join("g"));
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(&game).unwrap();
        assert!(link(&profile, &game, &Loader::BepInEx).is_err());
        fs::write(profile.join("winhttp.dll"), "w").unwrap();
        fs::write(profile.join("mods.json"), "[]").unwrap();
        link(&profile, &game, &Loader::BepInEx).unwrap();
        assert!(game.join("winhttp.dll").is_file());
        assert!(!game.join("mods.json").exists());
    }
}
