//! Chave e assinatura das versões.
//!
//!   assinar nova <arquivo-da-chave>
//!   assinar <arquivo-da-chave> <versão> <instalador> <versao.json>

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use modlink_core::update::{self, Update};
use std::fs;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["nova", key] => {
            ensure!(!Path::new(key).exists(), "já existe uma chave em {key}");
            if let Some(folder) = Path::new(key).parent() {
                fs::create_dir_all(folder)?;
            }
            let private = update::new_key()?;
            fs::write(key, STANDARD.encode(&private))?;
            println!("chave pública: {}", STANDARD.encode(update::public_key(&private)?));
        }
        [key, version, installer, output] => {
            let private = STANDARD.decode(fs::read_to_string(key)?.trim())?;
            let bytes = fs::read(installer)?;
            let manifest = serde_json::to_vec_pretty(&update::sign(&private, version, &bytes)?)?;
            // Confere com a chave que vai dentro do app: chave errada não sai daqui.
            Update::check(&manifest, &update::official_key()?, "0.0.0")?
                .context("número de versão inválido")?
                .accept(&bytes)?;
            fs::write(output, manifest)?;
        }
        _ => bail!("uso: assinar nova <chave> | assinar <chave> <versão> <instalador> <saida>"),
    }
    Ok(())
}
