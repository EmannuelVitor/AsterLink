//! O perfil de uma pessoa (foto, cor, frase e jogo favorito). O nosso fica em
//! `card.json`; o dos amigos em `cards/<id>.json`. Só passa de um PC ao outro
//! direto, nunca pelo servidor.

use anyhow::Result;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Maior foto, já em JPEG.
pub const MAX_PHOTO: usize = 100 * 1024;
/// Quantas cores de cartão o app tem. 0 = automática.
pub const COLORS: u8 = 6;
/// Capas e molduras que o app sabe desenhar. 0 = nenhuma.
pub const COVERS: u8 = 4;
pub const FRAMES: u8 = 3;
const MAX_PHRASE: usize = 60;
const MAX_GAME: usize = 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub color: u8,
    pub phrase: String,
    pub game: String,
    /// JPEG em base64. Vazio = sem foto.
    pub photo: String,
    #[serde(skip_serializing_if = "is_none")]
    pub cover: u8,
    #[serde(skip_serializing_if = "is_none")]
    pub frame: u8,
    /// Versão do app de quem mandou. Só viaja entre os PCs; vazio até a 0.3.1.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
}

fn is_none(choice: &u8) -> bool {
    *choice == 0
}

impl Card {
    /// Corta o que passa do limite e joga fora o que não serve.
    pub fn clean(self) -> Card {
        let text = |value: String, max| {
            let kept: String = value.chars().filter(|c| !c.is_control()).take(max).collect();
            kept.trim().to_string()
        };
        Card {
            color: if self.color <= COLORS { self.color } else { 0 },
            phrase: text(self.phrase, MAX_PHRASE),
            game: text(self.game, MAX_GAME),
            cover: if self.cover <= COVERS { self.cover } else { 0 },
            frame: if self.frame <= FRAMES { self.frame } else { 0 },
            app: self
                .app
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '.')
                .take(16)
                .collect(),
            photo: if is_jpeg(&self.photo) {
                self.photo
            } else {
                String::new()
            },
        }
    }

    pub fn load(path: &Path) -> Card {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Card>(&bytes).ok())
            .map(Card::clean)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec(self)?)?;
        fs::rename(temporary, path)?;
        Ok(())
    }
}

fn is_jpeg(base64: &str) -> bool {
    base64.len() <= MAX_PHOTO * 2
        && STANDARD.decode(base64).is_ok_and(|bytes| {
            bytes.len() <= MAX_PHOTO && bytes.starts_with(&[0xff, 0xd8, 0xff])
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(size: usize) -> String {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
        bytes.resize(size, 7);
        STANDARD.encode(bytes)
    }

    #[test]
    fn perfil_bom_passa_inteiro() {
        let card = Card {
            color: COLORS,
            phrase: "Só jogo de tanque".into(),
            game: "R.E.P.O.".into(),
            photo: jpeg(MAX_PHOTO),
            cover: COVERS,
            frame: FRAMES,
            app: "0.3.2".into(),
        };
        assert_eq!(card.clone().clean(), card);
    }

    #[test]
    fn quem_nao_mexeu_na_capa_manda_o_mesmo_perfil_de_antes() {
        // Senão um app desatualizado acharia o perfil diferente a cada conferida.
        let json = serde_json::to_string(&Card::default()).unwrap();
        assert_eq!(json, r#"{"color":0,"phrase":"","game":"","photo":""}"#);
    }

    #[test]
    fn exagero_e_lixo_sao_cortados() {
        let card = Card {
            color: COLORS + 1,
            phrase: format!("oi\n\u{7}{}", "a".repeat(200)),
            game: "b".repeat(200),
            photo: jpeg(MAX_PHOTO + 1),
            cover: COVERS + 1,
            frame: FRAMES + 1,
            app: "<b>1.0</b>".into(),
        }
        .clean();
        assert_eq!(card.color, 0);
        assert_eq!((card.cover, card.frame), (0, 0));
        assert_eq!(card.app, "1.0", "a versão é só número e ponto");
        assert_eq!(card.phrase, format!("oi{}", "a".repeat(58)));
        assert_eq!(card.game.chars().count(), 60);
        assert_eq!(card.photo, "", "foto grande demais sai");
    }

    #[test]
    fn so_jpeg_vira_foto() {
        for photo in [
            STANDARD.encode("<svg onload=x>"),
            "não é base64".into(),
            "x\" onerror=\"y".into(),
        ] {
            let card = Card {
                photo,
                ..Card::default()
            };
            assert_eq!(card.clean().photo, "");
        }
    }

    #[test]
    fn salva_e_le_de_volta() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cards").join("a.json");
        assert_eq!(Card::load(&path), Card::default());
        let card = Card {
            phrase: "oi".into(),
            photo: jpeg(100),
            ..Card::default()
        };
        card.save(&path).unwrap();
        assert_eq!(Card::load(&path), card);
    }
}
