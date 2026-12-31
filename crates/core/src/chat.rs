//! O que é uma conversa: o conteúdo de cada mensagem e o histórico guardado
//! neste PC. Quem envia e recebe é `net`.

use crate::community::Change;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Letras por mensagem.
pub const MAX_TEXT: usize = 2000;
/// Mensagens guardadas de cada conversa; as mais antigas saem.
pub const KEEP: usize = 500;

/// Um GIF do Klipy: só os endereços. Cada PC baixa direto de lá.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gif {
    pub url: String,
    /// Versão pequena, para a grade de busca.
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// Um mod que um amigo sugeriu. Vai só o jogo e o nome: o resto vem da lista
/// da Thunderstore de quem recebe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub game: String,
    /// `Autor-Nome`.
    pub full_name: String,
}

impl Suggestion {
    fn valid(&self) -> bool {
        let plain = |text: &str, max: usize| {
            !text.is_empty()
                && text.len() <= max
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-. ".contains(c))
        };
        plain(&self.game, 64) && plain(&self.full_name, 128) && self.full_name.contains('-')
    }
}

/// Um mod sugerido por amigos, juntando quem sugeriu.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggested {
    pub full_name: String,
    /// Nomes de quem sugeriu, o mais recente primeiro.
    pub from: Vec<String>,
    pub at_ms: u64,
}

/// O que vai cifrado numa mensagem.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    pub text: String,
    pub gif: Option<Gif>,
    pub suggestion: Option<Suggestion>,
    /// Pedido de um convidado num modpack comunitário; não entra na conversa.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
}

impl Content {
    /// Tira o que não se mostra e o que não se aceita de fora. `None` = não
    /// sobrou nada.
    pub fn clean(self) -> Option<Content> {
        let shown = |c: &char| *c == '\n' || !c.is_control();
        let text: String = self.text.chars().filter(shown).collect();
        let text: String = text.trim().chars().take(MAX_TEXT).collect();
        let gif = self.gif.filter(|g| klipy_media(&g.url)).map(|mut gif| {
            if !klipy_media(&gif.preview) {
                gif.preview.clear();
            }
            gif.width = gif.width.min(4096);
            gif.height = gif.height.min(4096);
            gif
        });
        if let Some(change) = self.change {
            return change.valid().then(|| Content {
                change: Some(change),
                ..Content::default()
            });
        }
        if let Some(suggestion) = self.suggestion {
            // O texto é para o app de versão antiga, que não desenha o cartão.
            return suggestion.valid().then(|| Content {
                text: format!("Sugestão de mod: {}", suggestion.full_name),
                gif: None,
                suggestion: Some(suggestion),
                change: None,
            });
        }
        (!text.is_empty() || gif.is_some()).then_some(Content {
            text,
            gif,
            suggestion: None,
            change: None,
        })
    }
}

/// Só os servidores de mídia do Klipy: nada de fazer o PC do amigo abrir um
/// endereço qualquer.
pub fn klipy_media(url: &str) -> bool {
    let odd = |c: char| !c.is_ascii_graphic() || "\"'<>\\`".contains(c);
    if url.len() > 500 || url.contains(odd) {
        return false;
    }
    let Some((host, _)) = url.strip_prefix("https://").and_then(|r| r.split_once('/')) else {
        return false;
    };
    host.strip_suffix(".klipy.com").is_some_and(|label| {
        label.starts_with("static")
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub mine: bool,
    pub at_ms: u64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub gif: Option<Gif>,
    #[serde(default)]
    pub suggestion: Option<Suggestion>,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub messages: Vec<Message>,
    pub unread: u32,
}

impl History {
    /// Sem arquivo (ou estragado), começa vazio.
    pub fn load(file: &Path) -> History {
        fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        let folder = file.parent().context("caminho sem pasta")?;
        fs::create_dir_all(folder)?;
        let temporary = file.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(self)?)?;
        fs::rename(temporary, file)?;
        Ok(())
    }

    /// `false` = já tinha (o servidor pode entregar duas vezes).
    pub fn add(&mut self, message: Message) -> bool {
        let same = |m: &Message| m.id == message.id && m.mine == message.mine;
        if self.messages.iter().any(same) {
            return false;
        }
        self.unread += u32::from(!message.mine);
        self.messages.push(message);
        self.messages.sort_by_key(|m| m.at_ms);
        let extra = self.messages.len().saturating_sub(KEEP);
        self.messages.drain(..extra);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(url: &str) -> Gif {
        Gif {
            url: url.into(),
            preview: String::new(),
            width: 10,
            height: 10,
        }
    }

    fn message(n: u64, mine: bool) -> Message {
        Message {
            id: n.to_string(),
            mine,
            at_ms: n,
            text: "oi".into(),
            gif: None,
            suggestion: None,
        }
    }

    #[test]
    fn so_aceita_gif_dos_servidores_do_klipy() {
        for good in [
            "https://static.klipy.com/ii/a1/b2.webp",
            "https://static2.klipy.com/x.gif",
        ] {
            assert!(klipy_media(good), "{good}");
        }
        for bad in [
            "http://static.klipy.com/x.gif",
            "https://static.klipy.com.mal.com/x.gif",
            "https://mal.com/static.klipy.com/x.gif",
            "https://static.klipy.com@mal.com/x.gif",
            "https://static.klipy.com:8080/x.gif",
            "https://staticklipy.com/x.gif",
            "https://static.evilklipy.com/x.gif",
            "https://static.klipy.com\\@mal.com/x.gif",
            "https://static.klipy.com/com espaco.gif",
            "https://static.klipy.com/a\"b.gif",
            "https://static.klipy.com",
            "javascript:alert(1)",
        ] {
            assert!(!klipy_media(bad), "{bad}");
        }
        let long = format!("https://static.klipy.com/{}", "a".repeat(600));
        assert!(!klipy_media(&long));
    }

    #[test]
    fn a_mensagem_e_limpa_antes_de_guardar() {
        let text = |t: &str| Content {
            text: t.into(),
            ..Content::default()
        };
        assert_eq!(text("  oi\u{7}\r\nvocê  ").clean().unwrap().text, "oi\nvocê");
        let long = "á".repeat(MAX_TEXT + 50);
        assert_eq!(text(&long).clean().unwrap().text.chars().count(), MAX_TEXT);
        assert_eq!(text(" \n ").clean(), None);

        let outside = Content {
            gif: Some(gif("https://mal.com/x.gif")),
            ..Content::default()
        };
        assert_eq!(outside.clean(), None, "GIF de fora não passa");
        let mut good = gif("https://static.klipy.com/x.webp");
        good.preview = "https://mal.com/p.gif".into();
        let cleaned = Content {
            gif: Some(good),
            ..Content::default()
        }
        .clean()
        .unwrap();
        assert_eq!(cleaned.gif.unwrap().preview, "");
    }

    #[test]
    fn a_sugestao_de_mod_leva_um_texto_e_recusa_nome_estranho() {
        let suggest = |game: &str, full_name: &str| Content {
            suggestion: Some(Suggestion {
                game: game.into(),
                full_name: full_name.into(),
            }),
            ..Content::default()
        };
        let cleaned = suggest("REPO", "Zehs-REPOLib").clean().unwrap();
        // App de versão antiga não conhece a sugestão e mostra o texto.
        assert_eq!(cleaned.text, "Sugestão de mod: Zehs-REPOLib");
        assert_eq!(cleaned.suggestion.unwrap().full_name, "Zehs-REPOLib");
        for bad in ["", "SemAutor", "Autor-Nome\n", "Autor-<img>", "../Autor-Nome"] {
            assert_eq!(suggest("REPO", bad).clean(), None, "{bad:?}");
        }
        assert_eq!(suggest("", "Zehs-REPOLib").clean(), None);
        assert_eq!(suggest(&"a".repeat(65), "Zehs-REPOLib").clean(), None);
    }

    #[test]
    fn historico_nao_repete_ordena_e_conta_as_nao_lidas() {
        let mut history = History::default();
        assert!(history.add(message(20, false)));
        assert!(history.add(message(10, true)));
        assert!(!history.add(message(20, false)), "entregue duas vezes");
        let order: Vec<u64> = history.messages.iter().map(|m| m.at_ms).collect();
        assert_eq!(order, [10, 20]);
        assert_eq!(history.unread, 1, "as minhas não contam");

        for n in 100..100 + KEEP as u64 {
            history.add(message(n, true));
        }
        assert_eq!(history.messages.len(), KEEP);
        assert_eq!(history.messages[0].at_ms, 100);
    }
}
