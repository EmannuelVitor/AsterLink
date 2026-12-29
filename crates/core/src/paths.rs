//! Validação de caminhos e nomes vindos de fora (zip, rede, código de perfil).

use std::path::{Path, PathBuf};

/// Normaliza um caminho relativo com `/`. Devolve `None` se ele puder sair da
/// pasta de destino ou não for um nome válido no Windows.
pub fn safe_relative(raw: &str) -> Option<String> {
    let unified = raw.replace('\\', "/");
    if unified.starts_with('/') || unified.len() > 400 {
        return None;
    }
    let mut parts = Vec::new();
    for part in unified.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if !is_safe_component(part) {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn is_safe_component(part: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
    part != ".."
        && !part.ends_with('.')
        && !part.ends_with(' ')
        && !part.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c))
        && !RESERVED.contains(&stem.as_str())
}

/// Junta `relative` a `base`, recusando qualquer caminho inseguro.
pub fn join(base: &Path, relative: &str) -> Option<PathBuf> {
    let clean = safe_relative(relative)?;
    Some(clean.split('/').fold(base.to_path_buf(), |acc, p| acc.join(p)))
}

/// `Autor-NomeDoMod`, como a Thunderstore identifica um pacote.
pub fn is_package_name(name: &str) -> bool {
    name.len() <= 200
        && name.split_once('-').is_some_and(|(owner, pkg)| {
            !owner.is_empty() && !pkg.is_empty()
        })
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Nome de perfil aceitável como nome de pasta.
pub fn clean_profile_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .take(48)
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();
    (!cleaned.is_empty() && is_safe_component(&cleaned)).then_some(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        for bad in ["../x", "a/../../x", "/etc/x", "C:/x", "a\\..\\..\\x", "con.txt", "a/b.", ""] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
        assert_eq!(safe_relative("plugins\\a.dll").as_deref(), Some("plugins/a.dll"));
        assert_eq!(safe_relative("./a//b").as_deref(), Some("a/b"));
    }

    #[test]
    fn profile_and_package_names() {
        assert_eq!(clean_profile_name(" ../Meu: perfil ").as_deref(), Some("..Meu perfil"));
        assert_eq!(clean_profile_name(".."), None);
        assert_eq!(clean_profile_name("///"), None);
        assert!(is_package_name("BepInEx-BepInExPack"));
        assert!(!is_package_name("semhifen"));
        assert!(!is_package_name("a-../b"));
    }
}
