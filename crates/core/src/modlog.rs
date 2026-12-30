//! O registro do BepInEx: que mods não carregaram e quais escreveram erro.
//! Só nomes saem daqui; o texto do registro fica no PC.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use modlink_proto::ModReport;

/// O que o registro diz até agora.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// O carregador terminou de carregar os mods.
    pub complete: bool,
    pub report: ModReport,
}

/// Quantos nomes entram em cada lista.
pub const MAX_LISTED: usize = 20;
/// Maior nome com o motivo.
const MAX_NAME: usize = 80;
/// Um registro que estoura é quase sempre o mesmo erro repetido.
const MAX_LOG: u64 = 16 * 1024 * 1024;

pub fn path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("BepInEx").join("LogOutput.log")
}

/// O registro escrito depois de `since`. O da vez passada não conta.
pub fn read_since(log: &Path, since: SystemTime) -> Option<Reading> {
    let file = fs::File::open(log).ok()?;
    if file.metadata().ok()?.modified().ok()? < since {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_LOG).read_to_end(&mut bytes).ok()?;
    Some(read(&String::from_utf8_lossy(&bytes)))
}

/// `[Error  :  Nome] mensagem`
fn line(text: &str) -> Option<(&str, &str, &str)> {
    let (head, message) = text.strip_prefix('[')?.split_once(']')?;
    let (level, source) = head.split_once(':')?;
    Some((level.trim(), source.trim(), message.trim()))
}

/// O que vem entre os colchetes depois de `start`: nome e versão.
fn named<'a>(message: &'a str, start: &str) -> Option<&'a str> {
    Some(message.strip_prefix(start)?.split_once(']')?.0)
}

pub fn read(log: &str) -> Reading {
    let mut complete = false;
    let mut loaded: Vec<&str> = Vec::new();
    let mut failed: Vec<(&str, &str)> = Vec::new();
    let mut errors: Vec<(&str, usize)> = Vec::new();
    for text in log.trim_start_matches('\u{feff}').lines() {
        let Some((level, source, message)) = line(text) else {
            continue;
        };
        if source != "BepInEx" {
            if matches!(level, "Error" | "Fatal") {
                match errors.iter_mut().find(|(name, _)| *name == source) {
                    Some((_, count)) => *count += 1,
                    None => errors.push((source, 1)),
                }
            }
            continue;
        }
        complete |= message.starts_with("Chainloader startup complete");
        if let Some(plugin) = named(message, "Loading [") {
            loaded.push(plugin);
        }
        let problem = if let Some(plugin) = named(message, "Error loading [") {
            Some((plugin, "erro ao carregar"))
        } else if let Some(plugin) = named(message, "Could not load [") {
            let why = if message.contains("incompatible") {
                "incompatível com outro mod"
            } else {
                "falta uma dependência"
            };
            Some((plugin, why))
        } else {
            named(message, "Skipping [")
                .filter(|_| message.contains("dependency that was not loaded"))
                .map(|plugin| (plugin, "falta uma dependência"))
        };
        if let Some(problem) = problem {
            if !failed.iter().any(|(plugin, _)| *plugin == problem.0) {
                failed.push(problem);
            }
        }
    }
    // `Nome 1.2.3`: a linha do mod usa só o nome.
    let name = |plugin: &str| plugin.rsplit_once(' ').map_or(plugin, |(name, _)| name).to_string();
    let broken: Vec<String> = failed.iter().map(|(plugin, _)| name(plugin)).collect();
    // Só conta erro de quem é mod: o do Unity não diz de quem é.
    let errored = errors
        .iter()
        .filter(|(source, _)| loaded.iter().any(|plugin| name(plugin) == *source))
        .filter(|(source, _)| !broken.iter().any(|name| name == source))
        .map(|(source, count)| {
            let times = if *count == 1 { "erro" } else { "erros" };
            format!("{source} ({count} {times})")
        })
        .collect();
    let failed = failed
        .iter()
        .map(|(plugin, why)| format!("{plugin} ({why})"))
        .collect();
    Reading {
        complete,
        report: clean(ModReport { failed, errored }),
    }
}

/// Listas curtas e sem caracteres estranhos, também quando vêm de outro PC.
pub fn clean(report: ModReport) -> ModReport {
    let list = |names: Vec<String>| {
        names
            .into_iter()
            .map(|name| name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>())
            .filter(|name| !name.trim().is_empty())
            .take(MAX_LISTED)
            .collect()
    };
    ModReport {
        failed: list(report.failed),
        errored: list(report.errored),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const LOG: &str = r"[Message:   BepInEx] BepInEx 5.4.21.0 - Lethal Company
[Info   :   BepInEx] 6 plugins to load
[Info   :   BepInEx] Loading [MoreCompany 1.9.1]
[Info   :MoreCompany] oi
[Error  :MoreCompany] Object reference not set
  at MoreCompany.Foo () [0x00000]
[Error  :MoreCompany] outra vez
[Info   :   BepInEx] Loading [Quebrado 0.1.0]
[Error  :   BepInEx] Error loading [Quebrado 0.1.0] : C:\Users\alguem\x.dll nao achado
[Error  :Quebrado] nao deveria contar duas vezes
[Error  :   BepInEx] Could not load [SemDep 1.0.0] because it has missing dependencies: LethalLib
[Warning:   BepInEx] Skipping [Filho 2.0.0] because it has a dependency that was not loaded. See previous errors for details.
[Error  :   BepInEx] Could not load [Rival 1.0.0] because it is incompatible with: x
[Warning:   BepInEx] Skipping [Velho 1.0.0] because a newer version exists (Velho 2.0.0)
[Error  : Unity Log] NullReferenceException
";

    #[test]
    fn separa_o_que_nao_carregou_do_que_deu_erro() {
        let reading = read(&format!("{LOG}[Message:   BepInEx] Chainloader startup complete\n"));
        assert!(reading.complete);
        assert_eq!(
            reading.report.failed,
            [
                "Quebrado 0.1.0 (erro ao carregar)",
                "SemDep 1.0.0 (falta uma dependência)",
                "Filho 2.0.0 (falta uma dependência)",
                "Rival 1.0.0 (incompatível com outro mod)",
            ]
        );
        assert_eq!(reading.report.errored, ["MoreCompany (2 erros)"]);
        assert!(!read(LOG).complete, "ainda carregando");
    }

    #[test]
    fn registro_sem_problema_nao_acusa_ninguem() {
        let reading = read("\u{feff}[Info   :   BepInEx] Loading [A 1.0]\r\n[Message:   BepInEx] Chainloader startup complete\r\n");
        assert_eq!(reading, Reading { complete: true, report: ModReport::default() });
    }

    #[test]
    fn muitos_erros_viram_uma_lista_curta() {
        let mut log = String::new();
        for i in 0..60 {
            log.push_str(&format!("[Error  :   BepInEx] Error loading [M{i} 1.0] : x\n"));
        }
        assert_eq!(read(&log).report.failed.len(), MAX_LISTED);
    }

    #[test]
    fn vale_so_o_registro_desta_vez() {
        let tmp = tempfile::tempdir().unwrap();
        let log = path(tmp.path());
        let before = SystemTime::now() - Duration::from_secs(60);
        assert!(read_since(&log, before).is_none(), "sem arquivo");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, "[Message:   BepInEx] Chainloader startup complete\n").unwrap();
        assert!(read_since(&log, before).unwrap().complete);
        let after = SystemTime::now() + Duration::from_secs(60);
        assert!(read_since(&log, after).is_none(), "registro da vez passada");
    }
}
