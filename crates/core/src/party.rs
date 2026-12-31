//! Regras da party que não dependem da rede: o que ela guarda, e quando o
//! convidado abre o jogo e entra na sala.

use anyhow::{bail, Result};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

pub use modlink_proto::{ModReport, PartyMember, Step};

/// Maior código de sala que o anfitrião pode escrever.
pub const MAX_CODE: usize = 32;

/// Uma chamada que ainda não foi respondida.
#[derive(Debug, Clone, Serialize)]
pub struct Invite {
    pub party: String,
    /// Identidade de quem chamou.
    pub host: String,
    pub host_name: String,
    pub game_id: String,
    pub profile: String,
    /// Compartilhamento do perfil no servidor.
    pub slot: String,
    /// O compartilhamento só existe enquanto a party durar.
    pub temporary: bool,
    /// Número da Steam do anfitrião. A tela não precisa dele.
    #[serde(skip)]
    pub host_steam: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Member {
    /// Vazio no PC de um convidado: ele só recebe nomes.
    pub id: String,
    pub name: String,
    pub step: Step,
    /// Só no PC do anfitrião.
    pub mods: Option<ModReport>,
}

/// A party em que este PC está, como anfitrião ou convidado.
#[derive(Debug, Clone, Serialize)]
pub struct Party {
    pub id: String,
    pub hosting: bool,
    /// Vazio quando o anfitrião é este PC.
    pub host: String,
    pub host_name: String,
    pub game_id: String,
    pub profile: String,
    pub slot: String,
    pub temporary: bool,
    #[serde(skip)]
    pub host_steam: u64,
    /// O anfitrião já clicou em Jogar.
    pub started: bool,
    pub code: String,
    /// Os convidados, sem o anfitrião.
    pub members: Vec<Member>,
    /// Como este PC está.
    pub step: Step,
    /// O que o registro dos mods deste PC mostrou.
    pub mods: Option<ModReport>,
}

/// O que se sabe agora, no PC de um convidado.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub started: bool,
    /// O modpack está igual ao do anfitrião.
    pub ready: bool,
    /// Sabemos ver quando este jogo chega ao menu.
    pub menu_game: bool,
    pub running: bool,
    /// Fomos nós que abrimos o jogo.
    pub launched: bool,
    pub at_menu: bool,
    pub lobby: Option<u64>,
    /// O pedido de entrada já foi mandado.
    pub joined: bool,
    /// O registro dos mods ainda não foi conferido.
    pub mods_pending: bool,
    /// Algum mod não carregou.
    pub mods_broken: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Wait,
    /// Abrir o jogo.
    Launch,
    /// Abrir o jogo já apontando para a sala.
    LaunchInto(u64),
    /// O jogo está no menu: pedir para entrar.
    Join(u64),
}

pub fn next(f: &Facts) -> Action {
    if !f.started || !f.ready {
        return Action::Wait;
    }
    if !f.launched && !f.running {
        // Jogo conhecido abre já e entra depois. Os outros só obedecem à sala
        // na abertura, então esperam ela aparecer.
        return match (f.menu_game, f.lobby) {
            (true, _) => Action::Launch,
            (false, Some(lobby)) => Action::LaunchInto(lobby),
            (false, None) => Action::Wait,
        };
    }
    match f.lobby {
        Some(lobby) if f.menu_game && f.at_menu && !f.joined && !f.mods_pending && !f.mods_broken => {
            Action::Join(lobby)
        }
        _ => Action::Wait,
    }
}

/// Por que os convidados ainda não são chamados depois de o anfitrião abrir o
/// jogo. `None`: os mods carregaram sem erro e a party pode começar.
pub fn hold_reason(running: bool, loaded: bool, mods: Option<&ModReport>) -> Option<&'static str> {
    match mods {
        _ if !running => Some("O jogo fechou antes de a conferência terminar"),
        Some(mods) if !mods.failed.is_empty() => Some("Há mod que não carregou"),
        Some(mods) if !mods.errored.is_empty() => Some("Há mod que deu erro"),
        Some(_) if loaded => None,
        _ => Some("Não deu para conferir os mods"),
    }
}

/// O convidado deve copiar o modpack de novo? `current`: o que ele já tem.
/// `tried`: a última versão que se tentou, tenha dado certo ou não.
pub fn needs_copy(current: Option<&str>, remote: &str, tried: Option<&str>) -> bool {
    tried.is_some_and(|tried| tried != remote) && current != Some(remote)
}

/// O mesmo endereço do "Entrar no jogo" da Steam.
pub fn join_link(appid: &str, lobby: u64, host_steam: u64) -> Result<String> {
    let digits = !appid.is_empty() && appid.chars().all(|c| c.is_ascii_digit());
    if !digits || lobby == 0 || host_steam == 0 {
        bail!("sala inválida");
    }
    Ok(format!("steam://joinlobby/{appid}/{lobby}/{host_steam}"))
}

/// Onde um jogo conhecido conta que chegou ao menu.
pub struct MenuLog {
    /// Relativo a `AppData\LocalLow`.
    pub file: &'static str,
    pub marker: &'static str,
}

pub fn menu_log(appid: &str) -> Option<MenuLog> {
    match appid {
        // Lethal Company: a linha sai quando ele passa a ouvir os convites.
        "1966720" => Some(MenuLog {
            file: r"ZeekerssRBLX\Lethal Company\Player.log",
            marker: "subcribing to steam callbacks",
        }),
        _ => None,
    }
}

/// O registro foi escrito depois de `since` e tem a marca do menu.
pub fn reached_menu(log: &Path, marker: &str, since: SystemTime) -> bool {
    let fresh = fs::metadata(log)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at >= since);
    fresh && fs::read(log).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(marker))
}

/// O código que o anfitrião escreveu, sem nada de estranho.
pub fn clean_code(code: &str) -> String {
    let visible = code.trim().chars().filter(|c| !c.is_control());
    visible.take(MAX_CODE).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn waiting() -> Facts {
        Facts {
            started: true,
            ready: true,
            ..Facts::default()
        }
    }

    #[test]
    fn nada_antes_do_anfitriao_jogar_ou_do_modpack_ficar_pronto() {
        let facts = Facts {
            menu_game: true,
            lobby: Some(7),
            at_menu: true,
            ..waiting()
        };
        assert_eq!(next(&Facts { started: false, ..facts.clone() }), Action::Wait);
        assert_eq!(next(&Facts { ready: false, ..facts }), Action::Wait);
    }

    #[test]
    fn jogo_conhecido_abre_ja_e_entra_quando_chega_ao_menu() {
        let mut facts = Facts {
            menu_game: true,
            ..waiting()
        };
        assert_eq!(next(&facts), Action::Launch);
        facts.launched = true;
        facts.lobby = Some(7);
        assert_eq!(next(&facts), Action::Wait, "ainda carregando");
        facts.running = true;
        facts.at_menu = true;
        assert_eq!(next(&facts), Action::Join(7));
        facts.joined = true;
        assert_eq!(next(&facts), Action::Wait, "o pedido vai uma vez só");
    }

    #[test]
    fn a_entrada_espera_a_conferencia_dos_mods() {
        let facts = Facts {
            menu_game: true,
            running: true,
            launched: true,
            at_menu: true,
            lobby: Some(7),
            ..waiting()
        };
        let checking = Facts { mods_pending: true, ..facts.clone() };
        assert_eq!(next(&checking), Action::Wait);
        let broken = Facts { mods_broken: true, ..facts.clone() };
        assert_eq!(next(&broken), Action::Wait, "com mod quebrado, só pelo botão");
        assert_eq!(next(&facts), Action::Join(7));
    }

    #[test]
    fn convidados_so_sao_chamados_com_o_jogo_do_anfitriao_limpo() {
        let clean = ModReport::default();
        let failed = ModReport { failed: vec!["A".into()], ..ModReport::default() };
        let errored = ModReport { errored: vec!["B".into()], ..ModReport::default() };
        assert_eq!(hold_reason(true, true, Some(&clean)), None);
        assert_eq!(hold_reason(true, true, Some(&failed)), Some("Há mod que não carregou"));
        assert_eq!(hold_reason(true, true, Some(&errored)), Some("Há mod que deu erro"));
        let closed = hold_reason(false, true, Some(&clean));
        assert_eq!(closed, Some("O jogo fechou antes de a conferência terminar"));
        let unread = Some("Não deu para conferir os mods");
        assert_eq!(hold_reason(true, false, Some(&clean)), unread, "o carregador não terminou");
        assert_eq!(hold_reason(true, false, None), unread);
    }

    #[test]
    fn jogo_desconhecido_espera_a_sala_e_abre_apontando_para_ela() {
        let mut facts = waiting();
        assert_eq!(next(&facts), Action::Wait);
        facts.lobby = Some(7);
        assert_eq!(next(&facts), Action::LaunchInto(7));
        facts.launched = true;
        facts.joined = true;
        assert_eq!(next(&facts), Action::Wait);
    }

    #[test]
    fn jogo_que_ja_estava_aberto_nao_abre_de_novo() {
        let mut facts = Facts {
            running: true,
            lobby: Some(7),
            ..waiting()
        };
        assert_eq!(next(&facts), Action::Wait, "sem saber o menu, fica o botão");
        facts.menu_game = true;
        facts.at_menu = true;
        assert_eq!(next(&facts), Action::Join(7));
    }

    #[test]
    fn copia_de_novo_so_quando_o_anfitriao_muda() {
        assert!(needs_copy(Some("a"), "b", Some("a")));
        assert!(!needs_copy(Some("b"), "b", Some("a")), "já está igual");
        assert!(!needs_copy(None, "b", Some("b")), "falhou: fica o botão");
        assert!(needs_copy(None, "c", Some("b")));
        assert!(!needs_copy(None, "b", None), "a primeira cópia ainda não rodou");
    }

    #[test]
    fn endereco_de_entrada_so_com_numeros() {
        assert_eq!(
            join_link("1966720", 109775244991168436, 76561197960265729).unwrap(),
            "steam://joinlobby/1966720/109775244991168436/76561197960265729"
        );
        assert!(join_link("1966720/x", 1, 2).is_err());
        assert!(join_link("", 1, 2).is_err());
        assert!(join_link("1", 0, 2).is_err());
    }

    #[test]
    fn menu_vale_so_o_registro_desta_vez() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("Player.log");
        let before = SystemTime::now() - Duration::from_secs(60);
        assert!(!reached_menu(&log, "pronto", before), "sem arquivo");
        fs::write(&log, "a\ncarregando\n").unwrap();
        assert!(!reached_menu(&log, "pronto", before));
        fs::write(&log, "a\npronto\n").unwrap();
        assert!(reached_menu(&log, "pronto", before));
        let after = SystemTime::now() + Duration::from_secs(60);
        assert!(!reached_menu(&log, "pronto", after), "registro da vez passada");
    }

    #[test]
    fn lethal_company_e_conhecido() {
        let known = menu_log("1966720").unwrap();
        assert!(known.file.ends_with("Player.log"));
        assert_eq!(known.marker, "subcribing to steam callbacks");
        assert!(menu_log("440").is_none());
    }

    #[test]
    fn codigo_da_sala_e_limpo_e_curto() {
        assert_eq!(clean_code("  AB\n12\u{7}  "), "AB12");
        assert_eq!(clean_code(&"x".repeat(80)).len(), MAX_CODE);
    }
}
