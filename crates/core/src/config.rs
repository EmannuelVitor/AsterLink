//! Configurações dos mods: listar, ler e mudar os arquivos do BepInEx.

use crate::pack::is_config_path;
use crate::paths::join;
use crate::profile::Profile;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

const FOLDER: &str = "BepInEx/config";
/// Maior arquivo que a tela abre para editar.
pub(crate) const MAX_EDIT: u64 = 512 * 1024;

#[derive(Debug, Serialize)]
pub struct ConfigFile {
    /// Relativo ao perfil.
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bool,
    Choice,
    Number,
    Text,
}

/// Uma linha `chave = valor`, com o que o BepInEx escreveu sobre ela.
#[derive(Debug, Serialize)]
pub struct Entry {
    pub section: String,
    pub key: String,
    pub value: String,
    pub description: String,
    pub kind: Kind,
    pub default: Option<String>,
    pub options: Vec<String>,
    pub range: Option<String>,
}

pub fn list(profile: &Profile) -> Vec<ConfigFile> {
    let mut found = Vec::new();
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
            let Ok(relative) = path.strip_prefix(&profile.dir) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if kind.is_file() && is_config_path(&relative) {
                let size = entry.metadata().map_or(0, |m| m.len());
                found.push(ConfigFile { path: relative, size });
            }
        }
    }
    found.sort_by_key(|f| f.path[FOLDER.len()..].to_lowercase());
    found
}

/// O arquivo pedido, só se for uma configuração que existe no perfil.
fn file(profile: &Profile, path: &str) -> Result<PathBuf> {
    let target = is_config_path(path).then(|| join(&profile.dir, path)).flatten();
    let target = target.filter(|t| fs::symlink_metadata(t).is_ok_and(|m| m.is_file()));
    let target = target.ok_or_else(|| anyhow!("esse arquivo de configuração não existe"))?;
    if fs::metadata(&target)?.len() > MAX_EDIT {
        bail!("arquivo grande demais para editar aqui; use Abrir pasta");
    }
    Ok(target)
}

pub fn read(profile: &Profile, path: &str) -> Result<String> {
    fs::read_to_string(file(profile, path)?).context("não deu para ler: o arquivo não é um texto")
}

/// Grava `text` se o arquivo ainda for o que foi aberto (`before`).
pub fn write(profile: &Profile, path: &str, before: &str, text: &str) -> Result<()> {
    let target = file(profile, path)?;
    // A tela troca CRLF por LF num campo de texto: comparar sem eles.
    let plain = |t: &str| t.replace("\r\n", "\n");
    let current = fs::read_to_string(&target)?;
    if plain(&current) != plain(before) {
        bail!("o arquivo mudou enquanto você editava; abra de novo");
    }
    if text.len() as u64 > MAX_EDIT {
        bail!("texto grande demais");
    }
    let windows = current.contains("\r\n");
    let text = if windows { plain(text).replace('\n', "\r\n") } else { text.to_string() };
    let temporary = target.with_extension("editando");
    fs::write(&temporary, text)?;
    fs::rename(temporary, target).context("não deu para salvar; o jogo está aberto?")
}

/// `[Secao]`
fn section_name(line: &str) -> Option<&str> {
    line.strip_prefix('[')?.strip_suffix(']')
}

/// `chave = valor`, fora de comentários.
fn pair(line: &str) -> Option<(&str, &str)> {
    if line.starts_with('#') || line.starts_with('[') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim())).filter(|(key, _)| !key.is_empty())
}

#[derive(Default)]
struct Comments {
    description: Vec<String>,
    setting: Option<String>,
    default: Option<String>,
    options: Vec<String>,
    range: Option<String>,
    multiple: bool,
}

impl Comments {
    fn add(&mut self, line: &str) {
        if let Some(text) = line.strip_prefix("##") {
            self.description.push(text.trim().to_string());
        } else if let Some(text) = line.strip_prefix("# Setting type:") {
            self.setting = Some(text.trim().to_string());
        } else if let Some(text) = line.strip_prefix("# Default value:") {
            self.default = Some(text.trim().to_string());
        } else if let Some(text) = line.strip_prefix("# Acceptable values:") {
            self.options = text.split(',').map(|o| o.trim().to_string()).collect();
        } else if let Some(text) = line.strip_prefix("# Acceptable value range:") {
            self.range = Some(text.trim().to_string());
        } else if line.starts_with("# Multiple values") {
            self.multiple = true;
        }
    }

    fn kind(&self) -> Kind {
        const NUMBERS: [&str; 10] = [
            "Byte", "SByte", "Int16", "UInt16", "Int32", "UInt32", "Int64", "UInt64", "Single", "Double",
        ];
        match self.setting.as_deref() {
            Some("Boolean") => Kind::Bool,
            _ if !self.options.is_empty() && !self.multiple => Kind::Choice,
            Some(name) if NUMBERS.contains(&name) => Kind::Number,
            _ => Kind::Text,
        }
    }
}

/// As entradas de um `.cfg` do BepInEx. Vazio se o arquivo não tiver esse jeito.
pub fn entries(text: &str) -> Vec<Entry> {
    let mut section = None;
    let mut comments = Comments::default();
    let mut found = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(name) = section_name(line) {
            section = Some(name.to_string());
            comments = Comments::default();
        } else if line.starts_with('#') {
            comments.add(line);
        } else if let (Some(section), Some((key, value))) = (&section, pair(line)) {
            let kind = comments.kind();
            let taken = std::mem::take(&mut comments);
            found.push(Entry {
                section: section.clone(),
                key: key.to_string(),
                value: value.to_string(),
                description: taken.description.join(" "),
                kind,
                default: taken.default,
                options: if kind == Kind::Choice { taken.options } else { Vec::new() },
                range: taken.range,
            });
        }
    }
    found
}

/// Troca o valor de uma chave, deixando o resto do arquivo como está.
pub fn set(text: &str, section: &str, key: &str, value: &str) -> Result<String> {
    if value.contains(['\n', '\r']) {
        bail!("o valor precisa ficar numa linha só");
    }
    let mut current = None;
    let mut done = false;
    let changed = text
        .split_inclusive('\n')
        .map(|whole| {
            let body = whole.trim_end_matches(['\n', '\r']);
            let line = body.trim_start_matches('\u{feff}').trim();
            if let Some(name) = section_name(line) {
                current = Some(name);
            } else if !done && current == Some(section) && pair(line).is_some_and(|(k, _)| k == key) {
                done = true;
                let start = &body[..body.find('=').unwrap_or(body.len())];
                let space = if value.is_empty() { "" } else { " " };
                return format!("{start}={space}{value}{}", &whole[body.len()..]);
            }
            whole.to_string()
        })
        .collect();
    if !done {
        bail!("a opção {key} não está mais no arquivo");
    }
    Ok(changed)
}

/// [`set`] que também acrescenta a opção, ou a seção, se não estiver lá.
pub fn put(text: &str, section: &str, key: &str, value: &str) -> String {
    if let Ok(changed) = set(text, section, key, value) {
        return changed;
    }
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{key} = {value}{end}");
    let mut out = String::new();
    let mut done = false;
    for whole in text.split_inclusive('\n') {
        out.push_str(whole);
        let body = whole.trim_start_matches('\u{feff}').trim();
        if !done && section_name(body) == Some(section) {
            done = true;
            if !whole.ends_with('\n') {
                out.push_str(end);
            }
            out.push_str(&line);
        }
    }
    if !done {
        if !out.is_empty() {
            if !out.ends_with('\n') {
                out.push_str(end);
            }
            out.push_str(end);
        }
        out.push_str(&format!("[{section}]{end}{line}"));
    }
    out
}

/// `have` já tem todas as opções de `wanted`, com os mesmos valores.
pub(crate) fn covers(have: &str, wanted: &[u8]) -> bool {
    let wanted = entries(&String::from_utf8_lossy(wanted));
    let have = entries(have);
    !wanted.is_empty()
        && wanted.iter().all(|w| {
            have.iter()
                .any(|h| h.section == w.section && h.key == w.key && h.value == w.value)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CFG: &str = "\u{feff}## Settings file was created by plugin Teste v1.0.0\r\n\
## Plugin GUID: teste\r\n\
\r\n\
[Geral]\r\n\
\r\n\
## Liga o efeito.\r\n\
## Segunda linha.\r\n\
# Setting type: Boolean\r\n\
# Default value: true\r\n\
Ligado = true\r\n\
\r\n\
# Setting type: Modo\r\n\
# Default value: A\r\n\
# Acceptable values: A, B, C\r\n\
Modo = B\r\n\
\r\n\
[Outra Parte]\r\n\
\r\n\
# Setting type: Single\r\n\
# Default value: 1.5\r\n\
# Acceptable value range: From 0 to 10\r\n\
Ligado = 2.5\r\n\
\r\n\
# Setting type: Canais\r\n\
# Default value: Info\r\n\
# Acceptable values: Info, Erro\r\n\
# Multiple values can be set at the same time by separating them with , (e.g. Debug, Warning)\r\n\
Canais = Info, Erro\r\n\
Sem comentario=\r\n";

    #[test]
    fn le_secoes_tipos_e_opcoes() {
        let found = entries(CFG);
        assert_eq!(found.len(), 5);
        let first = &found[0];
        assert_eq!((first.section.as_str(), first.key.as_str(), first.value.as_str()), ("Geral", "Ligado", "true"));
        assert_eq!(first.description, "Liga o efeito. Segunda linha.");
        assert_eq!((first.kind, first.default.as_deref()), (Kind::Bool, Some("true")));
        assert_eq!((found[1].kind, &found[1].options[..]), (Kind::Choice, &["A".to_string(), "B".into(), "C".into()][..]));
        assert_eq!((found[2].section.as_str(), found[2].kind), ("Outra Parte", Kind::Number));
        assert_eq!(found[2].range.as_deref(), Some("From 0 to 10"));
        assert_eq!(found[2].description, "", "o comentário não passa para a chave seguinte");
        assert_eq!((found[3].kind, found[3].value.as_str()), (Kind::Text, "Info, Erro"), "vários valores: texto");
        assert_eq!((found[4].key.as_str(), found[4].value.as_str()), ("Sem comentario", ""));
        assert!(entries("{ \"a\": 1 }").is_empty(), "outro formato não vira formulário");
    }

    #[test]
    fn muda_so_o_valor_pedido() {
        let changed = set(CFG, "Outra Parte", "Ligado", "7").unwrap();
        assert_eq!(changed, CFG.replace("Ligado = 2.5", "Ligado = 7"));
        let changed = set(CFG, "Geral", "Ligado", "false").unwrap();
        assert_eq!(changed, CFG.replace("Ligado = true", "Ligado = false"));
        assert!(set(CFG, "Geral", "Sumiu", "1").is_err());
        assert!(set(CFG, "Geral", "Ligado", "a\nb").is_err(), "um valor não vira duas linhas");
    }

    #[test]
    fn poe_o_valor_mesmo_que_a_opcao_ainda_nao_esteja_la() {
        assert_eq!(put(CFG, "Geral", "Modo", "C"), set(CFG, "Geral", "Modo", "C").unwrap());
        let added = put(CFG, "Geral", "Nova", "1");
        assert!(added.contains("[Geral]\r\nNova = 1\r\n"), "{added:?}");
        assert_eq!(added.replace("Nova = 1\r\n", ""), CFG);
        let added = put("[A]\nX = 1\n", "B", "Y", "2");
        assert_eq!(added, "[A]\nX = 1\n\n[B]\nY = 2\n");
        assert_eq!(put("", "B", "Y", "2"), "[B]\nY = 2\n");
    }

    #[test]
    fn so_mexe_em_configuracao_que_ja_existe_no_perfil() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = crate::profile::Profile::create(tmp.path(), "REPO", "p").unwrap();
        let folder = profile.dir.join("BepInEx/config");
        fs::create_dir_all(folder.join("mod")).unwrap();
        fs::write(folder.join("b.cfg"), "A = 1").unwrap();
        fs::write(folder.join("mod/a.json"), "{}").unwrap();
        fs::write(folder.join("x.dll"), "x").unwrap();

        let names: Vec<String> = list(&profile).into_iter().map(|f| f.path).collect();
        assert_eq!(names, ["BepInEx/config/b.cfg", "BepInEx/config/mod/a.json"]);
        assert_eq!(read(&profile, "BepInEx/config/b.cfg").unwrap(), "A = 1");
        write(&profile, "BepInEx/config/b.cfg", "A = 1", "A = 2").unwrap();
        assert_eq!(fs::read_to_string(folder.join("b.cfg")).unwrap(), "A = 2");
        assert!(write(&profile, "BepInEx/config/b.cfg", "A = 1", "A = 3").is_err(), "o jogo mudou no meio");
        assert!(write(&profile, "BepInEx/config/novo.cfg", "", "x").is_err(), "não cria arquivo");
        for bad in ["mods.json", "BepInEx/config/../../mods.json", "BepInEx/config/x.dll", "C:/x.cfg"] {
            assert!(read(&profile, bad).is_err(), "{bad}");
        }
    }
}
