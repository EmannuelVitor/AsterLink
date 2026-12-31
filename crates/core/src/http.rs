//! Downloads com limite de tamanho.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::time::Duration;

pub const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;

/// Permite trocar a rede por dados fixos nos testes.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Vec<u8>>;

    /// Só a rede de verdade (e o teste do envio) precisa disto.
    fn post(&self, url: &str, _content_type: &str, _body: &[u8]) -> Result<Vec<u8>> {
        bail!("envio não disponível: {url}")
    }
}

pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        Http {
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout_read(Duration::from_secs(60))
                .user_agent(concat!("AsterLink/", env!("CARGO_PKG_VERSION")))
                .build(),
        }
    }
}

impl Fetch for Http {
    fn get(&self, url: &str) -> Result<Vec<u8>> {
        if !url.starts_with("https://") {
            bail!("endereço recusado (não é https): {url}");
        }
        let response = self
            .agent
            .get(url)
            .call()
            .with_context(|| format!("falha ao baixar {url}"))?;
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_DOWNLOAD + 1)
            .read_to_end(&mut body)?;
        if body.len() as u64 > MAX_DOWNLOAD {
            bail!("arquivo grande demais: {url}");
        }
        Ok(body)
    }

    fn post(&self, url: &str, content_type: &str, body: &[u8]) -> Result<Vec<u8>> {
        if !url.starts_with("https://") {
            bail!("endereço recusado (não é https): {url}");
        }
        let sent = self.agent.post(url).set("Content-Type", content_type).send_bytes(body);
        let response = match sent {
            Err(ureq::Error::Status(429, _)) => bail!("muitas tentativas seguidas; espere um pouco"),
            other => other.with_context(|| format!("falha ao enviar para {url}"))?,
        };
        // A resposta é curta: o código.
        let mut reply = Vec::new();
        response.into_reader().take(64 * 1024).read_to_end(&mut reply)?;
        Ok(reply)
    }
}

/// Descompacta se o conteúdo for gzip; senão devolve como veio.
pub fn gunzip(bytes: Vec<u8>) -> Result<String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes.as_slice())
            .take(MAX_DOWNLOAD)
            .read_to_string(&mut text)?;
        Ok(text)
    } else {
        Ok(String::from_utf8(bytes)?)
    }
}
