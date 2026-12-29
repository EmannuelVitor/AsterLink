//! Para onde vai cada arquivo de um pacote, seguindo as regras do jogo.

use crate::catalog::{Game, InstallRule, Loader, Tracking};
use crate::paths::safe_relative;
use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

/// Total descompactado máximo de um pacote.
const MAX_UNPACKED: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub source: String,
    pub target: String,
    /// Arquivos de configuração: não são sobrescritos, desligados nem removidos.
    pub keep: bool,
}

/// Arquivos de um zip, com caminhos já validados.
pub fn read_zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let raw = entry.name().to_string();
        if entry.is_dir() || raw.ends_with('/') || raw.ends_with('\\') {
            continue;
        }
        let Some(path) = safe_relative(&raw) else {
            bail!("o pacote tem um caminho perigoso: {raw}");
        };
        let mut data = Vec::new();
        entry.take(MAX_UNPACKED - total + 1).read_to_end(&mut data)?;
        total += data.len() as u64;
        if total > MAX_UNPACKED {
            bail!("pacote grande demais");
        }
        files.insert(path, data);
    }
    Ok(files)
}

/// Pacote do próprio carregador (BepInExPack, lovely).
pub fn plan_loader(game: &Game, root: &str, files: &[String]) -> Vec<Placement> {
    let prefix = if root.trim().is_empty() {
        String::new()
    } else {
        format!("{}/", root.trim_matches('/').to_lowercase())
    };
    files
        .iter()
        .filter_map(|source| {
            if game.loader == Loader::Lovely {
                let lower = source.to_lowercase();
                let target = match lower.as_str() {
                    "version.dll" | "winmm.dll" => lower.clone(),
                    _ if lower.starts_with("lovely/") => format!("mods/{source}"),
                    _ => return None,
                };
                return Some(Placement {
                    source: source.clone(),
                    target,
                    keep: false,
                });
            }
            if !source.to_lowercase().starts_with(&prefix) {
                return None;
            }
            let target = source[prefix.len()..].to_string();
            let lower = target.to_lowercase();
            if ["manifest.json", "readme.md", "icon.png"].contains(&lower.as_str()) {
                return None;
            }
            Some(Placement {
                source: source.clone(),
                keep: lower.starts_with("bepinex/config/"),
                target,
            })
        })
        .collect()
}

/// Pacote comum de mod.
pub fn plan_mod(game: &Game, full_name: &str, files: &[String]) -> Vec<Placement> {
    if game.loader == Loader::Lovely {
        return files
            .iter()
            .map(|source| Placement {
                source: source.clone(),
                target: format!("mods/{full_name}/{source}"),
                keep: false,
            })
            .collect();
    }

    let mut rules = Vec::new();
    flatten_rules(&game.rules, "", &mut rules);
    files
        .iter()
        .filter_map(|source| {
            let parts: Vec<&str> = source.split('/').collect();
            // A primeira pasta (de cima para baixo) com o nome de uma rota decide.
            for depth in 0..parts.len() - 1 {
                if let Some(rule) = rule_for_folder(&rules, &parts[..=depth]) {
                    let rest = parts[depth + 1..].join("/");
                    return Some(place(rule, full_name, source, &rest));
                }
            }
            let name = parts[parts.len() - 1];
            let rule = rule_for_file(&rules, name)?;
            Some(place(rule, full_name, source, name))
        })
        .collect()
}

struct FlatRule<'a> {
    route: String,
    rule: &'a InstallRule,
}

fn flatten_rules<'a>(rules: &'a [InstallRule], parent: &str, out: &mut Vec<FlatRule<'a>>) {
    for rule in rules {
        let route = if parent.is_empty() {
            rule.route.clone()
        } else {
            format!("{parent}/{}", rule.route)
        };
        flatten_rules(&rule.sub_routes, &route, out);
        out.push(FlatRule { route, rule });
    }
}

/// Regra cuja rota termina no nome da pasta; vence a que casa mais níveis.
fn rule_for_folder<'a>(rules: &'a [FlatRule<'a>], path: &[&str]) -> Option<&'a FlatRule<'a>> {
    rules
        .iter()
        .map(|flat| {
            let matched = flat
                .route
                .rsplit('/')
                .zip(path.iter().rev())
                .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
                .count();
            (matched, flat)
        })
        .filter(|(matched, _)| *matched > 0)
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map(|(_, flat)| flat)
}

/// Extensão mais longa vence (`.mm.dll` antes de `.dll`); senão, o local padrão.
fn rule_for_file<'a>(rules: &'a [FlatRule<'a>], name: &str) -> Option<&'a FlatRule<'a>> {
    let lower = name.to_lowercase();
    rules
        .iter()
        .filter_map(|flat| {
            let length = flat
                .rule
                .default_file_extensions
                .iter()
                .filter(|ext| lower.ends_with(&ext.to_lowercase()))
                .map(String::len)
                .max()?;
            Some((length, flat))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, flat)| flat)
        .or_else(|| rules.iter().find(|flat| flat.rule.is_default_location))
}

fn place(flat: &FlatRule, full_name: &str, source: &str, rest: &str) -> Placement {
    let route = &flat.route;
    let (target, keep) = match flat.rule.tracking_method {
        Tracking::None => (format!("{route}/{rest}"), true),
        Tracking::State => (format!("{route}/{rest}"), false),
        Tracking::Subdir | Tracking::SubdirNoFlatten | Tracking::PackageZip => {
            (format!("{route}/{full_name}/{rest}"), false)
        }
    };
    Placement {
        source: source.to_string(),
        target,
        keep,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::catalog::tests::sample;
    use std::io::Write;

    pub(crate) fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn targets(plan: &[Placement]) -> Vec<&str> {
        plan.iter().map(|p| p.target.as_str()).collect()
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn backslash_zip_installs_correctly() {
        let files = read_zip(&zip_of(&[("plugins\\a.dll", "x")])).unwrap();
        let names: Vec<String> = files.into_keys().collect();
        let catalog = sample();
        let plan = plan_mod(catalog.game("REPO").unwrap(), "Me-Mod", &names);
        assert_eq!(targets(&plan), ["BepInEx/plugins/Me-Mod/a.dll"]);
    }

    #[test]
    fn zip_with_traversal_is_refused() {
        assert!(read_zip(&zip_of(&[("../evil.dll", "x")])).is_err());
    }

    #[test]
    fn plugins_go_to_author_name_folder() {
        let catalog = sample();
        let plan = plan_mod(
            catalog.game("REPO").unwrap(),
            "Me-Mod",
            &strings(&[
                "manifest.json",
                "Loose.dll",
                "Hook.mm.dll",
                "BepInEx/plugins/sub/b.dll",
                "patchers/p.dll",
                "config/me.cfg",
                "assets/img.png",
            ]),
        );
        assert_eq!(
            targets(&plan),
            [
                "BepInEx/plugins/Me-Mod/manifest.json",
                "BepInEx/plugins/Me-Mod/Loose.dll",
                "BepInEx/monomod/Me-Mod/Hook.mm.dll",
                "BepInEx/plugins/Me-Mod/sub/b.dll",
                "BepInEx/patchers/Me-Mod/p.dll",
                "BepInEx/config/me.cfg",
                "BepInEx/plugins/Me-Mod/img.png",
            ]
        );
        assert!(plan[5].keep);
    }

    #[test]
    fn loader_pack_strips_root() {
        let catalog = sample();
        let plan = plan_loader(
            catalog.game("REPO").unwrap(),
            "BepInExPack",
            &strings(&[
                "manifest.json",
                "BepInExPack/winhttp.dll",
                "BepInExPack/BepInEx/core/BepInEx.dll",
                "BepInExPack/BepInEx/config/BepInEx.cfg",
            ]),
        );
        assert_eq!(
            targets(&plan),
            ["winhttp.dll", "BepInEx/core/BepInEx.dll", "BepInEx/config/BepInEx.cfg"]
        );
        assert!(plan[2].keep);
    }

    #[test]
    fn lovely_layout() {
        let catalog = sample();
        let game = catalog.game("Balatro").unwrap();
        let loader = plan_loader(game, "", &strings(&["version.dll", "lovely/a.toml", "icon.png"]));
        assert_eq!(targets(&loader), ["version.dll", "mods/lovely/a.toml"]);
        let plugin = plan_mod(game, "Me-Mod", &strings(&["main.lua"]));
        assert_eq!(targets(&plugin), ["mods/Me-Mod/main.lua"]);
    }
}
