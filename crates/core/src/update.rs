//! Atualização do próprio app: só instala o que foi assinado pelo dono do projeto.

use crate::http::{Fetch, Http, MAX_DOWNLOAD};
use crate::link::sha256;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// De onde vêm as versões oficiais.
pub const RELEASES: &str = "https://github.com/EmannuelVitor/AsterLink/releases/latest/download";
pub const MANIFEST: &str = "versao.json";
pub const INSTALLER: &str = "AsterLink-instalar.exe";
/// Chave pública das versões oficiais. A privada fica só com o dono.
const OFFICIAL_KEY: &str = "EFDo6S0hp4DskcXK38J/sAc5fKEd+egU4WcrZzS1348=";

/// O que o `versao.json` de um lançamento diz.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub version: String,
    pub sha256: String,
    pub signature: String,
}

impl Update {
    /// O que a assinatura cobre: a versão e o conteúdo do instalador.
    fn signed_text(version: &str, sha256: &str) -> String {
        format!("asterlink\n{version}\n{sha256}")
    }

    /// `Ok(None)` = não há nada mais novo que `current`.
    pub fn check(manifest: &[u8], public_key: &[u8], current: &str) -> Result<Option<Update>> {
        let update: Update = serde_json::from_slice(manifest).context("versao.json ilegível")?;
        let signature = STANDARD.decode(&update.signature).context("assinatura ilegível")?;
        let text = Self::signed_text(&update.version, &update.sha256);
        UnparsedPublicKey::new(&ED25519, public_key)
            .verify(text.as_bytes(), &signature)
            .map_err(|_| anyhow!("a assinatura da atualização não confere"))?;
        Ok(newer(&update.version, current).then_some(update))
    }

    pub fn accept(&self, installer: &[u8]) -> Result<()> {
        if sha256(installer) != self.sha256 {
            bail!("o instalador baixado não é o que foi assinado");
        }
        Ok(())
    }
}

fn parts(version: &str) -> Option<[u64; 3]> {
    let mut numbers = version.split('.').map(|n| n.parse().ok());
    let found = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(found)
}

pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((parts(candidate), parts(current)), (Some(a), Some(b)) if a > b)
}

pub fn official_key() -> Result<Vec<u8>> {
    Ok(STANDARD.decode(OFFICIAL_KEY)?)
}

fn key_pair(private: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8(private).map_err(|_| anyhow!("chave de assinatura inválida"))
}

pub fn new_key() -> Result<Vec<u8>> {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| anyhow!("não consegui gerar a chave"))?;
    Ok(key.as_ref().to_vec())
}

pub fn public_key(private: &[u8]) -> Result<Vec<u8>> {
    Ok(key_pair(private)?.public_key().as_ref().to_vec())
}

pub fn sign(private: &[u8], version: &str, installer: &[u8]) -> Result<Update> {
    let sha256 = sha256(installer);
    let text = Update::signed_text(version, &sha256);
    let signature = STANDARD.encode(key_pair(private)?.sign(text.as_bytes()));
    Ok(Update {
        version: version.into(),
        sha256,
        signature,
    })
}

fn download(url: &str) -> Result<Vec<u8>> {
    // Sem https só neste PC, para testar uma atualização de ponta a ponta.
    if url.starts_with("http://127.0.0.1:") {
        let mut body = Vec::new();
        ureq::get(url)
            .call()?
            .into_reader()
            .take(MAX_DOWNLOAD)
            .read_to_end(&mut body)?;
        return Ok(body);
    }
    Http::default().get(url)
}

/// Pergunta se há versão mais nova em `base`.
pub fn find(base: &str, current: &str) -> Result<Option<Update>> {
    let manifest = download(&format!("{base}/{MANIFEST}"))?;
    Update::check(&manifest, &official_key()?, current)
}

/// O instalador de uma versão já conferida.
pub fn installer(base: &str, update: &Update) -> Result<Vec<u8>> {
    let bytes = download(&format!("{base}/{INSTALLER}"))?;
    update.accept(&bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> (Vec<u8>, Vec<u8>) {
        let private = new_key().unwrap();
        let public = public_key(&private).unwrap();
        (private, public)
    }

    fn manifest(private: &[u8], version: &str, installer: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&sign(private, version, installer).unwrap()).unwrap()
    }

    #[test]
    fn so_versao_mais_nova_conta() {
        assert!(newer("0.1.2", "0.1.1"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(!newer("0.1.1", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(!newer("abc", "0.1.1"));
        assert!(!newer("0.2", "0.1.1"));
    }

    #[test]
    fn oferece_so_o_que_e_novo_e_assinado() {
        let (private, public) = keys();
        let file = manifest(&private, "0.2.0", b"instalador");
        let found = Update::check(&file, &public, "0.1.2").unwrap().unwrap();
        assert_eq!(found.version, "0.2.0");
        found.accept(b"instalador").unwrap();
        assert!(found.accept(b"instaladoR").is_err(), "arquivo trocado");
        assert!(Update::check(&file, &public, "0.2.0").unwrap().is_none());
        assert!(Update::check(&file, &public, "0.3.0").unwrap().is_none(), "não volta versão");
    }

    #[test]
    fn recusa_o_que_foi_mexido() {
        let (private, public) = keys();
        let file = manifest(&private, "0.2.0", b"instalador");
        let text = String::from_utf8(file.clone()).unwrap();

        let version = text.replace("0.2.0", "9.0.0");
        assert!(Update::check(version.as_bytes(), &public, "0.1.2").is_err());

        let mut other: Update = serde_json::from_slice(&file).unwrap();
        other.sha256 = crate::link::sha256(b"outro programa");
        let other = serde_json::to_vec(&other).unwrap();
        assert!(Update::check(&other, &public, "0.1.2").is_err());

        let (_, stranger) = keys();
        assert!(Update::check(&file, &stranger, "0.1.2").is_err());
    }
}
