//! Busca de GIFs no Klipy. O pedido sai do PC da pessoa, como eles exigem, e
//! nada é guardado. A chave vem do servidor de amigos.

use crate::chat::{klipy_media, Gif};
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const API: &str = "https://api.klipy.com/api/v1";

#[derive(Debug, Serialize)]
pub struct Item {
    pub title: String,
    #[serde(flatten)]
    pub gif: Gif,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    pub has_next: bool,
}

/// Busca vazia = os em alta.
fn address(key: &str, query: &str, page: u32, customer: &str) -> Result<String> {
    if key.is_empty() || key.len() > 128 || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
        bail!("a chave do Klipy do servidor está errada");
    }
    let query: String = query.trim().chars().take(100).collect();
    let kind = if query.is_empty() { "trending" } else { "search" };
    let mut url = format!(
        "{API}/{key}/gifs/{kind}?page={page}&per_page=24&locale=pt_BR&customer_id={}",
        encode(customer)
    );
    if !query.is_empty() {
        url.push_str("&q=");
        url.push_str(&encode(&query));
    }
    Ok(url)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// A ordem é a do Klipy. Sai só o que não dá para mostrar.
fn parse(json: &str) -> Result<Page> {
    let unreadable = || anyhow!("resposta ilegível do Klipy");
    let root: Value = serde_json::from_str(json).map_err(|_| unreadable())?;
    let data = &root["data"];
    let list = data["data"].as_array().ok_or_else(unreadable)?;
    let items = list
        .iter()
        .filter_map(|item| {
            // O primeiro tamanho e formato que existir, só dos endereços deles.
            let pick = |wanted: &[(&str, &str)]| {
                wanted.iter().find_map(|(size, format)| {
                    let media = &item["file"][*size][*format];
                    let url = media["url"].as_str().filter(|u| klipy_media(u))?;
                    let side = |name: &str| media[name].as_u64().unwrap_or(0).min(4096) as u32;
                    Some((url.to_string(), side("width"), side("height")))
                })
            };
            let (url, width, height) =
                pick(&[("md", "webp"), ("md", "gif"), ("sm", "webp"), ("sm", "gif")])?;
            let preview = pick(&[("sm", "webp"), ("xs", "webp"), ("xs", "gif"), ("sm", "gif")])
                .map_or_else(|| url.clone(), |p| p.0);
            Some(Item {
                title: item["title"].as_str().unwrap_or_default().chars().take(80).collect(),
                gif: Gif {
                    url,
                    preview,
                    width,
                    height,
                },
            })
        })
        .collect();
    Ok(Page {
        items,
        has_next: data["has_next"].as_bool().unwrap_or(false),
    })
}

pub fn search(key: &str, query: &str, page: u32, customer: &str) -> Result<Page> {
    let url = address(key, query, page, customer)?;
    let response = ureq::get(&url).timeout(Duration::from_secs(10)).call();
    let body = match response {
        Ok(response) => response.into_string()?,
        // O endereço leva a chave: o erro não pode repeti-lo.
        Err(ureq::Error::Status(429, _)) => bail!("o Klipy atingiu o limite desta hora"),
        Err(ureq::Error::Status(code, _)) => bail!("o Klipy recusou a busca (HTTP {code})"),
        Err(ureq::Error::Transport(_)) => bail!("não deu para falar com o Klipy"),
    };
    parse(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endereco_leva_a_busca_codificada() {
        assert_eq!(
            address("Ab1", "", 1, "c9").unwrap(),
            "https://api.klipy.com/api/v1/Ab1/gifs/trending?page=1&per_page=24&locale=pt_BR&customer_id=c9"
        );
        assert_eq!(
            address("Ab1", " gato & pão ", 2, "c9").unwrap(),
            "https://api.klipy.com/api/v1/Ab1/gifs/search?page=2&per_page=24&locale=pt_BR&customer_id=c9&q=gato%20%26%20p%C3%A3o"
        );
        // A chave vira parte do caminho: nada além de letras e números.
        assert!(address("a/../b", "", 1, "c").is_err());
        assert!(address("", "", 1, "c").is_err());
    }

    #[test]
    fn le_os_resultados_na_ordem_do_klipy() {
        let media = |name: &str| format!(r#"{{"url":"https://static.klipy.com/{name}","width":164,"height":256}}"#);
        let json = format!(
            r#"{{"result":true,"data":{{"has_next":true,"data":[
              {{"type":"gif","title":"um","file":{{"md":{{"webp":{md},"gif":{gif}}},"sm":{{"webp":{sm}}}}}}},
              {{"type":"ad","content":"<b>anuncio</b>"}},
              {{"type":"gif","title":"dois","file":{{"md":{{"gif":{gif}}},"xs":{{"gif":{xs}}}}}}},
              {{"type":"gif","title":"fora","file":{{"md":{{"webp":{{"url":"https://mal.com/x.webp"}}}}}}}}
            ]}}}}"#,
            md = media("md.webp"),
            gif = media("md.gif"),
            sm = media("sm.webp"),
            xs = media("xs.gif"),
        );
        let page = parse(&json).unwrap();
        assert!(page.has_next);
        let got: Vec<(&str, &str, &str)> = page
            .items
            .iter()
            .map(|i| (i.title.as_str(), i.gif.url.as_str(), i.gif.preview.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("um", "https://static.klipy.com/md.webp", "https://static.klipy.com/sm.webp"),
                ("dois", "https://static.klipy.com/md.gif", "https://static.klipy.com/xs.gif"),
            ]
        );
        assert_eq!((page.items[0].gif.width, page.items[0].gif.height), (164, 256));
        assert!(parse(r#"{"result":false}"#).is_err());
        assert!(parse("não é json").is_err());
    }
}
