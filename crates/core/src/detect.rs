//! Detecção de jogos instalados pela Steam.

use crate::catalog::Catalog;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct SteamApp {
    pub appid: String,
    pub dir: PathBuf,
}

/// Pasta da Steam, lida do registro do Windows.
#[cfg(windows)]
pub fn steam_root() -> Option<PathBuf> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Valve\\Steam")
        .ok()?;
    let path: String = key.get_value("SteamPath").ok()?;
    let path = PathBuf::from(path.replace('/', "\\"));
    path.is_dir().then_some(path)
}

#[cfg(not(windows))]
pub fn steam_root() -> Option<PathBuf> {
    None
}

/// Valores de todas as linhas `"chave" "valor"` de um arquivo VDF/ACF.
fn vdf_values(text: &str, wanted: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let tokens = quoted_tokens(line);
            match tokens.as_slice() {
                [key, value] if key.eq_ignore_ascii_case(wanted) => Some(value.clone()),
                _ => None,
            }
        })
        .collect()
}

fn quoted_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut token = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => token.extend(chars.next()),
                other => token.push(other),
            }
        }
        tokens.push(token);
    }
    tokens
}

/// Todos os jogos instalados em todas as bibliotecas. Arquivos ilegíveis são ignorados.
pub fn scan_steam(root: &Path) -> Vec<SteamApp> {
    let mut libraries = vec![root.to_path_buf()];
    if let Ok(text) = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        libraries.extend(vdf_values(&text, "path").into_iter().map(PathBuf::from));
    }

    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for library in libraries {
        let steamapps = library.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let (Some(appid), Some(installdir)) = (
                vdf_values(&text, "appid").into_iter().next(),
                vdf_values(&text, "installdir").into_iter().next(),
            ) else {
                continue;
            };
            let dir = steamapps.join("common").join(installdir);
            if dir.is_dir() && seen.insert(appid.clone()) {
                apps.push(SteamApp { appid, dir });
            }
        }
    }
    apps
}

/// Arte que a própria Steam já baixou para a biblioteca dela.
#[derive(Debug, Default)]
pub struct Art {
    pub hero: Option<PathBuf>,
    pub logo: Option<PathBuf>,
}

pub fn art(steam_root: &Path, appid: &str) -> Art {
    let mut found = Art::default();
    if appid.is_empty() || !appid.chars().all(|c| c.is_ascii_digit()) {
        return found;
    }
    let base = steam_root.join("appcache").join("librarycache").join(appid);
    // Jogos antigos guardam na raiz; os novos, em subpastas com nomes aleatórios.
    let mut folders = vec![base.clone()];
    folders.extend(
        fs::read_dir(&base)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir()),
    );
    for folder in folders {
        let pick = |name: &str| Some(folder.join(name)).filter(|p| p.is_file());
        found.hero = found.hero.or_else(|| pick("library_hero.jpg"));
        found.logo = found.logo.or_else(|| pick("logo.png"));
    }
    found
}

/// Id do jogo no catálogo -> instalação encontrada.
pub fn match_games(catalog: &Catalog, apps: &[SteamApp]) -> HashMap<String, SteamApp> {
    let by_id: HashMap<&str, &SteamApp> = apps.iter().map(|a| (a.appid.as_str(), a)).collect();
    catalog
        .games
        .iter()
        .filter_map(|game| {
            let app = game.steam_ids.iter().find_map(|id| by_id.get(id.as_str()))?;
            Some((game.id.clone(), (*app).clone()))
        })
        .collect()
}

/// Há um processo com um destes nomes? Na dúvida, responde que não.
#[cfg(windows)]
pub fn running(exe_names: &[String]) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let wanted: Vec<String> = exe_names.iter().map(|e| e.to_lowercase()).collect();
    // SAFETY: a fotografia é fechada antes de sair, e a entrada leva o tamanho
    // que o Windows exige.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() && !found {
            let name = &entry.szExeFile;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            found = wanted.contains(&String::from_utf16_lossy(&name[..len]).to_lowercase());
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

#[cfg(not(windows))]
pub fn running(_exe_names: &[String]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(library: &Path, appid: &str, dir: &str) {
        let steamapps = library.join("steamapps");
        fs::create_dir_all(steamapps.join("common").join(dir)).unwrap();
        fs::write(
            steamapps.join(format!("appmanifest_{appid}.acf")),
            format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"),
        )
        .unwrap();
    }

    // Perguntado a cada poucos segundos com o jogo aberto: não pode abrir outro programa.
    #[cfg(windows)]
    #[test]
    fn looking_for_a_process_is_cheap() {
        let started = std::time::Instant::now();
        for _ in 0..10 {
            assert!(running(&["EXPLORER.EXE".into()]));
        }
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_millis(1500), "{took:?}");
    }

    #[cfg(windows)]
    #[test]
    fn sees_running_processes() {
        assert!(running(&["explorer.exe".into()]));
        assert!(!running(&["nao-existe-mesmo.exe".into()]));
    }

    #[test]
    fn scans_two_libraries() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, other) = (tmp.path().join("steam"), tmp.path().join("other"));
        manifest(&root, "2379780", "Balatro");
        manifest(&other, "3241660", "REPO");
        let escaped = other.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n \"1\"\n {{\n  \"path\"  \"{escaped}\"\n }}\n}}\n"),
        )
        .unwrap();

        let found = match_games(&crate::catalog::tests::sample(), &scan_steam(&root));
        assert_eq!(found.len(), 2);
        assert!(found["REPO"].dir.ends_with("REPO"));
    }

    #[test]
    fn ignores_broken_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        manifest(tmp.path(), "1", "Ok");
        fs::write(tmp.path().join("steamapps/appmanifest_2.acf"), "lixo \" sem fim").unwrap();
        assert_eq!(scan_steam(tmp.path()).len(), 1);
    }

    #[test]
    fn finds_art_in_both_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("appcache/librarycache/7");
        fs::create_dir_all(cache.join("abc")).unwrap();
        fs::write(cache.join("logo.png"), "l").unwrap();
        fs::write(cache.join("abc/library_hero.jpg"), "h").unwrap();
        let found = art(tmp.path(), "7");
        assert!(found.hero.unwrap().ends_with("library_hero.jpg"));
        assert!(found.logo.is_some());
        assert!(art(tmp.path(), "../7").logo.is_none());
    }

    #[test]
    fn missing_steam_is_empty() {
        assert!(scan_steam(Path::new("Z:/nao/existe")).is_empty());
    }
}
