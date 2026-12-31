//! O registro do BepInEx: que mods não carregaram e quais escreveram erro.
//! Só nomes saem daqui; o texto do registro fica no PC.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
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
/// A partir de quantas vezes o erro de um mod deixa de ser um tropeço.
pub const REPEATS: usize = 100;
/// Quanto de registro novo se lê de cada vez.
const MAX_CHUNK: u64 = 4 * 1024 * 1024;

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
        report: clean(ModReport {
            failed,
            errored,
            repeating: Vec::new(),
        }),
    }
}

/// Só letras e números: `SCP 999`, `SCP999` e o começo da pilha se encontram.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// O nome como aparece em "Meus mods" (`Autor-Nome`), se der para achar.
pub fn package(plugin: &str, mods: &[impl AsRef<str>]) -> String {
    let wanted = plain(plugin);
    mods.iter()
        .map(AsRef::as_ref)
        .find(|full| full.split_once('-').is_some_and(|(_, name)| plain(name) == wanted))
        .unwrap_or(plugin)
        .to_string()
}

/// Os erros que se repetem enquanto o jogo roda, lidos aos pedaços. Os do Unity
/// não dizem de quem são: quem diz é a pilha.
#[derive(Default)]
pub struct Repeats {
    /// Até onde o registro já foi lido.
    offset: u64,
    /// O começo de uma linha que ainda não terminou.
    rest: Vec<u8>,
    /// Os mods carregados, e quantos erros cada um tem.
    plugins: Vec<(String, usize)>,
    /// Há um erro do Unity aberto, esperando o fim da pilha.
    open: bool,
    /// O mod mais de fora na pilha dele: a biblioteca não leva a culpa.
    culprit: Option<usize>,
}

impl Repeats {
    /// Lê o que entrou no registro desde a última vez.
    pub fn follow(&mut self, log: &Path, since: SystemTime) {
        let Ok(mut file) = fs::File::open(log) else {
            return;
        };
        let Ok(meta) = file.metadata() else {
            return;
        };
        if !meta.modified().is_ok_and(|at| at >= since) {
            return;
        }
        // O registro recomeçou.
        if meta.len() < self.offset {
            *self = Repeats::default();
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if file.take(MAX_CHUNK).read_to_end(&mut bytes).is_err() {
            return;
        }
        self.offset += bytes.len() as u64;
        self.feed(&bytes);
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.rest.extend_from_slice(bytes);
        let Some(end) = self.rest.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let whole: Vec<u8> = self.rest.drain(..=end).collect();
        for text in String::from_utf8_lossy(&whole).lines() {
            self.take(text.trim_start_matches('\u{feff}').trim());
        }
    }

    fn take(&mut self, text: &str) {
        let Some((level, source, message)) = line(text) else {
            // `Mod.Classe.Método (...)`: um quadro da pilha.
            if self.open {
                let root = text.split('.').next().unwrap_or_default();
                if !root.contains(char::is_whitespace) {
                    self.culprit = self.find(root).or(self.culprit);
                }
            }
            return;
        };
        if let Some(found) = self.culprit.take() {
            self.plugins[found].1 += 1;
        }
        self.open = false;
        if source == "BepInEx" {
            let loading = named(message, "Loading [");
            if let Some((name, _)) = loading.and_then(|plugin| plugin.rsplit_once(' ')) {
                if self.find(name).is_none() {
                    self.plugins.push((name.to_string(), 0));
                }
            }
        } else if matches!(level, "Error" | "Fatal") {
            match self.find(source) {
                Some(found) => self.plugins[found].1 += 1,
                None => self.open = source == "Unity Log",
            }
        }
    }

    fn find(&self, name: &str) -> Option<usize> {
        let wanted = plain(name);
        self.plugins.iter().position(|(plugin, _)| plain(plugin) == wanted)
    }

    /// Quem passou de [`REPEATS`], do que mais errou para o que menos.
    pub fn names(&self) -> Vec<String> {
        let mut bad: Vec<_> = self.plugins.iter().filter(|(_, n)| *n >= REPEATS).collect();
        bad.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        bad.into_iter()
            .take(MAX_LISTED)
            .map(|(name, _)| name.clone())
            .collect()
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
        repeating: list(report.repeating),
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

    const LOADED: &str = "[Info   :   BepInEx] Loading [Gnomes 2.1.7]\n\
        [Info   :   BepInEx] Loading [SnowyLib 1.30.1]\n\
        [Info   :   BepInEx] Loading [SCP999 2.4.0]\n\
        [Message:   BepInEx] Chainloader startup complete\n";
    /// Como o Unity escreve no registro: o erro, "Stack trace:" e a pilha.
    const GNOME: &str = "[Error  : Unity Log] MissingMethodException: Method not found: void A.B()\n\
        Stack trace:\n\
        Gnomes.src.Items.GnomeItem.Update () (at C:/x/GnomeItem.cs:62)\n\n";
    const SLIME: &str = "[Error  : Unity Log] NullReferenceException: Object reference not set\n\
        Stack trace:\n\
        SnowyLib.EnemyAIExtensions.TargetClosestEnemy (EnemyAI e) (at ./E.cs:52)\n\
        SCP999.SCP999AI.DoAIInterval () (at ./SCP999AI.cs:285)\n\
        (wrapper dynamic-method) GameNetcodeStuff.PlayerControllerB.DMD<x>()\n\n";
    const VANILLA: &str = "[Error  : Unity Log] NullReferenceException\n\
        Stack trace:\n\
        EnemyAI.Update () (at <abc>:0)\n\
        UnityEngine.DebugLogHandler:LogException(Exception, Object)\n\n";

    fn repeated(log: &str) -> Vec<String> {
        let mut repeats = Repeats::default();
        // Em pedaços que cortam as linhas ao meio, como o jogo vai escrevendo.
        for piece in log.as_bytes().chunks(37) {
            repeats.feed(piece);
        }
        repeats.names()
    }

    #[test]
    fn erro_que_se_repete_aponta_o_mod_pela_pilha() {
        let log = [LOADED, &GNOME.repeat(150), &SLIME.repeat(120), &VANILLA.repeat(500)].concat();
        // Do que mais erra para o que menos; a biblioteca não leva a culpa.
        assert_eq!(repeated(&log), ["Gnomes", "SCP999"]);
    }

    #[test]
    fn poucos_erros_nao_acusam_ninguem() {
        let log = [LOADED, &GNOME.repeat(REPEATS - 1), "[Info   :Gnomes] fim\n"].concat();
        assert_eq!(repeated(&log), Vec::<String>::new());
        let log = [LOADED, &GNOME.repeat(REPEATS), "[Info   :Gnomes] fim\n"].concat();
        assert_eq!(repeated(&log), ["Gnomes"]);
    }

    #[test]
    fn erro_escrito_pelo_proprio_mod_tambem_conta() {
        let line = "[Error  :    Gnomes] falhou de novo\n";
        let log = [LOADED, &line.repeat(REPEATS + 1)].concat();
        assert_eq!(repeated(&log), ["Gnomes"]);
    }

    #[test]
    fn o_aviso_usa_o_nome_que_aparece_em_meus_mods() {
        let mods = ["Outro-GnomesExtra", "Sconeys-Gnomes", "ProjectSCP-SCP999"];
        assert_eq!(package("Gnomes", &mods), "Sconeys-Gnomes");
        assert_eq!(package("SCP 999", &mods), "ProjectSCP-SCP999");
        assert_eq!(package("Sumido", &mods), "Sumido");
    }

    #[test]
    fn le_so_o_que_entrou_no_registro_desde_a_ultima_vez() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let log = path(tmp.path());
        let since = SystemTime::now() - Duration::from_secs(60);
        let mut repeats = Repeats::default();
        repeats.follow(&log, since);
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, [LOADED, &GNOME.repeat(REPEATS / 2)].concat()).unwrap();
        repeats.follow(&log, since);
        assert!(repeats.names().is_empty());
        let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
        file.write_all(GNOME.repeat(REPEATS / 2 + 1).as_bytes()).unwrap();
        drop(file);
        repeats.follow(&log, since);
        repeats.follow(&log, since);
        assert_eq!(repeats.names(), ["Gnomes"]);
        // Um registro que recomeçou zera a conta.
        fs::write(&log, LOADED).unwrap();
        repeats.follow(&log, since);
        assert!(repeats.names().is_empty());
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
