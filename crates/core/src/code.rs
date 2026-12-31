//! Códigos de perfil do r2modman: ler e gerar.

use crate::http::Fetch;
use crate::install::read_zip;
use crate::paths::is_package_name;
use crate::profile::Profile;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Write};

const BASE_URL: &str = "https://thunderstore.io/api/experimental/legacyprofile/get/";
const CREATE_URL: &str = "https://thunderstore.io/api/experimental/legacyprofile/create/";
const PREFIX: &str = "#r2modman";
/// O mesmo limite do r2modman.
pub const MAX_EXPORT: usize = 20_000_000;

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

#[derive(Serialize, Deserialize)]
struct Export {
    #[serde(rename = "profileName")]
    name: String,
    mods: Vec<ExportMod>,
}

#[derive(Serialize, Deserialize)]
struct ExportMod {
    name: String,
    version: ExportVersion,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Serialize, Deserialize)]
struct ExportVersion {
    major: u64,
    minor: u64,
    patch: u64,
}

fn yes() -> bool {
    true
}

pub struct Exported {
    pub zip: Vec<u8>,
    /// Mods de fora da Thunderstore, que um código não leva.
    pub local: usize,
    /// Configurações grandes demais para ir junto.
    pub skipped: usize,
}

/// O perfil no formato que o r2modman importa: a lista e as configurações.
pub fn export_zip(profile: &Profile) -> Result<Exported> {
    let mut mods = Vec::new();
    let mut local = 0;
    for installed in &profile.mods {
        if installed.local {
            local += 1;
            continue;
        }
        let [major, minor, patch] = crate::store::version_key(&installed.version);
        mods.push(ExportMod {
            name: installed.full_name.clone(),
            version: ExportVersion { major, minor, patch },
            enabled: installed.enabled,
        });
    }
    let manifest = serde_yaml::to_string(&Export {
        name: profile.name.clone(),
        mods,
    })?;

    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("export.r2x", options)?;
    writer.write_all(manifest.as_bytes())?;
    let (configs, skipped) = crate::manager::collect_configs(profile);
    for (path, bytes) in configs {
        // Dentro do zip, `BepInEx/config/x` vai como `config/x`.
        let inside = path.strip_prefix("BepInEx/").unwrap_or(&path);
        writer.start_file(inside, options)?;
        writer.write_all(&bytes)?;
    }
    Ok(Exported {
        zip: writer.finish()?.into_inner(),
        local,
        skipped,
    })
}

/// Guarda o perfil na Thunderstore e devolve o código. Quem tiver o código baixa.
pub fn upload(fetch: &dyn Fetch, zip: &[u8]) -> Result<String> {
    if zip.len() > MAX_EXPORT {
        bail!("o modpack é grande demais para virar código (limite de 20 MB)");
    }
    let body = format!("{PREFIX}\n{}", base64::engine::general_purpose::STANDARD.encode(zip));
    let reply = fetch.post(CREATE_URL, "application/octet-stream", body.as_bytes())?;
    #[derive(Deserialize)]
    struct Created {
        key: String,
    }
    let created: Created = serde_json::from_slice(&reply).context("a Thunderstore respondeu algo inesperado")?;
    if !is_code(&created.key) {
        bail!("a Thunderstore respondeu algo inesperado");
    }
    Ok(created.key)
}

fn is_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 64 && code.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

pub fn fetch_code(fetch: &dyn Fetch, code: &str) -> Result<Imported> {
    let code = code.trim();
    if !is_code(code) {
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
    use crate::profile::{InstalledMod, Profile};

    #[test]
    fn o_que_exportamos_volta_igual() {
        let tmp = tempfile::tempdir().unwrap();
        let mut profile = Profile::create(tmp.path(), "REPO", "Turma: sexta").unwrap();
        let add = |full_name: &str, version: &str, enabled: bool, local: bool| InstalledMod {
            full_name: full_name.into(),
            version: version.into(),
            enabled,
            local,
            ..InstalledMod::default()
        };
        profile.mods = vec![
            add("A-Um", "1.2.3", true, false),
            add("B-Dois", "10.0.1", false, false),
            add("Local-Meu", "1.0.0", true, true),
        ];
        profile.save().unwrap();
        let config = profile.dir.join("BepInEx/config");
        std::fs::create_dir_all(config.join("sub")).unwrap();
        std::fs::write(config.join("sub/a.cfg"), "Chave = 1").unwrap();
        std::fs::write(config.join("nao.dll"), "x").unwrap();

        let export = export_zip(&profile).unwrap();
        assert_eq!(export.local, 1, "mod de fora da Thunderstore não cabe num código");
        let back = parse_export(&export.zip).unwrap();
        assert_eq!(back.name, profile.name);
        let mods: Vec<_> = back.mods.iter().map(|m| (m.full_name.as_str(), m.version.as_str(), m.enabled)).collect();
        assert_eq!(mods, [("A-Um", "1.2.3", true), ("B-Dois", "10.0.1", false)]);
        assert_eq!(back.configs, [("BepInEx/config/sub/a.cfg".to_string(), b"Chave = 1".to_vec())]);
        // O r2modman espera `config/...` dentro do zip.
        let files = read_zip(&export.zip).unwrap();
        assert!(files.contains_key("config/sub/a.cfg"));
    }

    #[test]
    fn envio_usa_o_formato_do_r2modman_e_devolve_o_codigo() {
        struct Server(std::cell::RefCell<Vec<(String, String, Vec<u8>)>>);
        impl Fetch for Server {
            fn get(&self, _: &str) -> Result<Vec<u8>> {
                bail!("não usado")
            }
            fn post(&self, url: &str, content_type: &str, body: &[u8]) -> Result<Vec<u8>> {
                self.0.borrow_mut().push((url.into(), content_type.into(), body.to_vec()));
                Ok(br#"{"key":"0190ab12-cdef-7000-8000-000000000001"}"#.to_vec())
            }
        }
        let server = Server(Default::default());
        let code = upload(&server, b"PK").unwrap();
        assert_eq!(code, "0190ab12-cdef-7000-8000-000000000001");
        let sent = server.0.borrow();
        assert_eq!(sent[0].0, "https://thunderstore.io/api/experimental/legacyprofile/create/");
        assert_eq!(sent[0].1, "application/octet-stream");
        assert_eq!(sent[0].2, b"#r2modman\nUEs=");
        // Grande demais nem sai daqui.
        assert!(upload(&server, &vec![0; MAX_EXPORT + 1]).is_err());
        assert_eq!(sent.len(), 1);
    }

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
