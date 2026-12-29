//! Importação dos códigos de perfil do r2modman.

use crate::http::Fetch;
use crate::install::read_zip;
use crate::paths::is_package_name;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::Deserialize;

const BASE_URL: &str = "https://thunderstore.io/api/experimental/legacyprofile/get/";
const PREFIX: &str = "#r2modman";

#[derive(Debug)]
pub struct ImportedMod {
    pub full_name: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct Imported {
    pub name: String,
    pub mods: Vec<ImportedMod>,
    /// (caminho no perfil, conteúdo)
    pub configs: Vec<(String, Vec<u8>)>,
}

#[derive(Deserialize)]
struct Export {
    #[serde(rename = "profileName")]
    name: String,
    mods: Vec<ExportMod>,
}

#[derive(Deserialize)]
struct ExportMod {
    name: String,
    version: ExportVersion,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Deserialize)]
struct ExportVersion {
    major: u64,
    minor: u64,
    patch: u64,
}

fn yes() -> bool {
    true
}

pub fn fetch_code(fetch: &dyn Fetch, code: &str) -> Result<Imported> {
    let code = code.trim();
    if code.is_empty() || code.len() > 64 || !code.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        bail!("código inválido");
    }
    let body = fetch
        .get(&format!("{BASE_URL}{code}/"))
        .context("código não encontrado (ele pode ter expirado)")?;
    let text = String::from_utf8(body)?;
    let encoded = text
        .strip_prefix(PREFIX)
        .ok_or_else(|| anyhow!("isso não é um perfil do r2modman"))?;
    let zip = base64::engine::general_purpose::STANDARD.decode(encoded.trim())?;
    parse_export(&zip)
}

pub fn parse_export(zip: &[u8]) -> Result<Imported> {
    let mut files = read_zip(zip)?;
    let manifest = files
        .remove("export.r2x")
        .ok_or_else(|| anyhow!("perfil sem export.r2x"))?;
    let export: Export = serde_yaml::from_slice(&manifest).context("export.r2x inválido")?;
    let mods = export
        .mods
        .into_iter()
        .filter(|m| is_package_name(&m.name))
        .map(|m| ImportedMod {
            full_name: m.name,
            version: format!("{}.{}.{}", m.version.major, m.version.minor, m.version.patch),
            enabled: m.enabled,
        })
        .collect();
    let configs = files
        .into_iter()
        .filter_map(|(path, data)| {
            // O r2modman guarda `config/x.cfg` como atalho para `BepInEx/config/x.cfg`.
            let path = match path.strip_prefix("config/") {
                Some(rest) => format!("BepInEx/config/{rest}"),
                None => path,
            };
            crate::pack::is_config_path(&path).then_some((path, data))
        })
        .collect();
    Ok(Imported {
        name: export.name,
        mods,
        configs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::zip_of;

    #[test]
    fn parses_r2modman_export() {
        let yaml = "profileName: Turma\nmods:\n  - name: A-b\n    version:\n      major: 1\n      minor: 2\n      patch: 3\n    enabled: false\n";
        let zip = zip_of(&[
            ("export.r2x", yaml),
            ("config/a.cfg", "x"),
            ("BepInEx/plugins/evil.dll", "x"),
        ]);
        let p = parse_export(&zip).unwrap();
        assert_eq!(p.name, "Turma");
        assert_eq!(p.mods[0].version, "1.2.3");
        assert!(!p.mods[0].enabled);
        assert_eq!(p.configs.len(), 1);
        assert_eq!(p.configs[0].0, "BepInEx/config/a.cfg");
    }
}
