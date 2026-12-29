//! O que a janela faz por baixo: entende a linha de comando, acha a pasta e
//! roda o instalador NSIS que vai dentro dela.

use anyhow::{bail, Result};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const APP: &str = "AsterLink.exe";

extern "system" {
    fn GetCommandLineW() -> *const u16;
}

/// A linha de comando como o Windows entregou, sem separar em pedaços.
pub fn command_line() -> String {
    // SAFETY: o Windows devolve um texto terminado em zero que dura o processo todo.
    unsafe {
        let start = GetCommandLineW();
        let length = (0..).take_while(|&i| *start.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(start, length))
    }
}

/// Tudo o que vem depois do nome do programa, do jeito que veio. O `/D=` do
/// instalador vai sem aspas e pode ter espaços, então não dá para separar.
pub fn tail(command_line: &str) -> &str {
    let rest = match command_line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').map(|(_, rest)| rest),
        None => command_line.split_once(' ').map(|(_, rest)| rest),
    };
    rest.unwrap_or_default().trim_start()
}

/// `/S` sozinho antes do `/D=`: instalar sem janela.
pub fn is_silent(tail: &str) -> bool {
    let switches = tail.split("/D=").next().unwrap_or_default();
    switches.split_whitespace().any(|switch| switch == "/S")
}

pub fn target_folder(chosen: &Path) -> PathBuf {
    let already = chosen
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("AsterLink"));
    if already {
        chosen.to_path_buf()
    } else {
        chosen.join("AsterLink")
    }
}

/// O instalador registra `<pasta>\\AsterLink.exe` como ícone.
pub fn previous_folder(display_icon: &str) -> Option<PathBuf> {
    let folder = Path::new(display_icon.trim_matches('"')).parent()?;
    folder.is_absolute().then(|| folder.to_path_buf())
}

pub fn app_is_open(folder: &Path) -> bool {
    let exe = folder.join(APP);
    exe.is_file() && fs::OpenOptions::new().write(true).open(exe).is_err()
}

pub fn can_write(folder: &Path) -> bool {
    let probe = folder.join(format!(".asterlink-teste-{}", std::process::id()));
    let written = fs::create_dir_all(folder).and_then(|_| fs::write(&probe, b""));
    let _ = fs::remove_file(probe);
    written.is_ok()
}

/// Roda o instalador de dentro com os argumentos dados e devolve o código dele.
pub fn run(engine: &[u8], tail: &str) -> Result<i32> {
    if engine.is_empty() {
        bail!("este instalador foi montado sem conteúdo");
    }
    // Pasta nova e vazia: nada ali consegue se passar por parte do programa.
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let folder = std::env::temp_dir().join(format!(
        "asterlink-instalar-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&folder)?;
    let file = folder.join("motor.exe");
    let status = fs::write(&file, engine)
        .and_then(|_| Command::new(&file).raw_arg(tail).status());
    let _ = fs::remove_dir_all(&folder);
    Ok(status?.code().unwrap_or(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn le_a_linha_de_comando_deste_processo() {
        assert!(command_line().contains("asterlink"));
    }

    #[test]
    fn separa_o_programa_dos_argumentos() {
        assert_eq!(
            tail(r#""C:\a b\x.exe" /S /ATUALIZAR /D=C:\Meu  Jogo\AsterLink"#),
            r"/S /ATUALIZAR /D=C:\Meu  Jogo\AsterLink"
        );
        assert_eq!(tail("x.exe  /S"), "/S");
        assert_eq!(tail(r#""C:\x.exe""#), "");
        assert_eq!(tail("x.exe"), "");
    }

    #[test]
    fn so_a_chave_s_sozinha_instala_sem_janela() {
        assert!(is_silent(r"/S /ATUALIZAR /D=C:\A"));
        assert!(is_silent("/NCRC /S"));
        assert!(!is_silent(""));
        assert!(!is_silent("/s"));
        assert!(!is_silent("/SEM"));
        assert!(!is_silent(r"/D=C:\x /S"), "depois do /D= é parte do caminho");
    }

    #[test]
    fn pasta_escolhida_ganha_asterlink() {
        assert_eq!(
            target_folder(Path::new(r"D:\Jogos")),
            PathBuf::from(r"D:\Jogos\AsterLink")
        );
        assert_eq!(
            target_folder(Path::new(r"D:\Jogos\asterlink")),
            PathBuf::from(r"D:\Jogos\asterlink")
        );
    }

    #[test]
    fn pasta_anterior_vem_do_icone_registrado() {
        assert_eq!(
            previous_folder(r"C:\A B\AsterLink\AsterLink.exe"),
            Some(PathBuf::from(r"C:\A B\AsterLink"))
        );
        assert_eq!(
            previous_folder(r#""C:\A\AsterLink.exe""#),
            Some(PathBuf::from(r"C:\A"))
        );
        assert_eq!(previous_folder(""), None);
        assert_eq!(previous_folder("AsterLink.exe"), None);
    }

    #[test]
    fn percebe_o_app_aberto() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!app_is_open(tmp.path()), "nada instalado");
        let exe = tmp.path().join("AsterLink.exe");
        fs::write(&exe, "x").unwrap();
        assert!(!app_is_open(tmp.path()));
        // Um programa rodando não deixa ninguém abrir o arquivo dele para gravar.
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&exe)
            .unwrap();
        assert!(app_is_open(tmp.path()));
    }

    #[test]
    fn sabe_se_da_para_gravar_na_pasta() {
        let tmp = tempfile::tempdir().unwrap();
        let new = tmp.path().join("a").join("AsterLink");
        assert!(can_write(&new));
        assert_eq!(fs::read_dir(&new).unwrap().count(), 0, "não deixa lixo");
        let file = tmp.path().join("arquivo");
        fs::write(&file, "x").unwrap();
        assert!(!can_write(&file.join("AsterLink")));
    }

    #[test]
    fn sem_motor_nao_instala() {
        assert!(run(&[], "/S").is_err());
    }
}
