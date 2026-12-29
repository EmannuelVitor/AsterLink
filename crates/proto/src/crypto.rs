//! Identidade X25519, código de amizade, chave de cada par e prova de posse.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::fmt;
use x25519_dalek::{PublicKey, StaticSecret};

/// Sem I, L, O e U: não se confundem ao ditar.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_CHARS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}

/// Chave privada deste PC.
#[derive(Clone)]
pub struct Secret(pub [u8; 32]);

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Um id é a chave pública em 64 dígitos hexadecimais.
pub fn key_from_hex(text: &str) -> Result<[u8; 32], Error> {
    let bad = Error("chave inválida");
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad);
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| bad)?;
    }
    Ok(key)
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).expect("sem fonte de números aleatórios");
    bytes
}

/// X25519, recusando chaves que anulam o segredo.
fn agree(secret: &Secret, theirs: [u8; 32]) -> Result<[u8; 32], Error> {
    let shared = StaticSecret::from(secret.0).diffie_hellman(&PublicKey::from(theirs));
    if !shared.was_contributory() {
        return Err(Error("chave inválida"));
    }
    Ok(shared.to_bytes())
}

fn auth_mac(shared: &[u8; 32], nonce: &str, id: &str) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(shared).expect("HMAC aceita qualquer chave");
    mac.update(b"modlink auth v1");
    mac.update(nonce.as_bytes());
    mac.update(id.to_ascii_lowercase().as_bytes());
    mac
}

pub fn public_id(secret: &Secret) -> String {
    hex_encode(PublicKey::from(&StaticSecret::from(secret.0)).as_bytes())
}

pub fn code_of(id: &str) -> Result<String, Error> {
    let digest = Sha256::digest(key_from_hex(id)?);
    let mut bits = [0u8; 8];
    bits.copy_from_slice(&digest[..8]);
    let bits = u64::from_be_bytes(bits);
    let mut code = String::with_capacity(14);
    for i in 0..CODE_CHARS {
        if i > 0 && i % 4 == 0 {
            code.push('-');
        }
        code.push(ALPHABET[(bits >> (59 - 5 * i)) as usize & 31] as char);
    }
    Ok(code)
}

pub fn normalize_code(text: &str) -> Option<String> {
    let mut code = String::with_capacity(14);
    let mut count = 0;
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) || count == CODE_CHARS {
            return None;
        }
        if count > 0 && count % 4 == 0 {
            code.push('-');
        }
        code.push(c);
        count += 1;
    }
    (count == CODE_CHARS).then_some(code)
}

pub fn pair_key(secret: &Secret, their_id: &str) -> Result<[u8; 32], Error> {
    let theirs = key_from_hex(their_id)?;
    let shared = agree(secret, theirs)?;
    let mine = public_id(secret);
    let theirs = their_id.to_ascii_lowercase();
    let (first, second) = if mine < theirs {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(None, &shared)
        .expand(format!("modlink friend v1{first}{second}").as_bytes(), &mut key)
        .map_err(|_| Error("chave inválida"))?;
    Ok(key)
}

pub fn context(kind: &str, from: &str, to: &str) -> String {
    format!("{kind}|{from}|{to}")
}

pub fn seal_bytes(key: &[u8; 32], plain: &[u8], context: &str) -> Vec<u8> {
    let nonce = random_bytes::<12>();
    let payload = Payload {
        msg: plain,
        aad: context.as_bytes(),
    };
    let sealed = ChaCha20Poly1305::new(key.into())
        .encrypt(Nonce::from_slice(&nonce), payload)
        .expect("cifrar em memória não falha");
    [&nonce[..], &sealed].concat()
}

pub fn open_bytes(key: &[u8; 32], sealed: &[u8], context: &str) -> Result<Vec<u8>, Error> {
    let bad = Error("conteúdo cifrado inválido");
    if sealed.len() < 12 {
        return Err(bad);
    }
    let (nonce, rest) = sealed.split_at(12);
    let payload = Payload {
        msg: rest,
        aad: context.as_bytes(),
    };
    ChaCha20Poly1305::new(key.into())
        .decrypt(Nonce::from_slice(nonce), payload)
        .map_err(|_| bad)
}

pub fn seal(key: &[u8; 32], plain: &[u8], context: &str) -> String {
    BASE64.encode(seal_bytes(key, plain, context))
}

pub fn open(key: &[u8; 32], sealed: &str, context: &str) -> Result<Vec<u8>, Error> {
    let bytes = BASE64
        .decode(sealed)
        .map_err(|_| Error("conteúdo cifrado inválido"))?;
    open_bytes(key, &bytes, context)
}

pub fn proof(secret: &Secret, server_key: &str, nonce: &str) -> Result<String, Error> {
    let shared = agree(secret, key_from_hex(server_key)?)?;
    Ok(hex_encode(
        &auth_mac(&shared, nonce, &public_id(secret)).finalize().into_bytes(),
    ))
}

pub fn verify(server_secret: &Secret, id: &str, nonce: &str, proof: &str) -> bool {
    let Ok(shared) = key_from_hex(id).and_then(|theirs| agree(server_secret, theirs)) else {
        return false;
    };
    let Ok(proof) = key_from_hex(proof) else {
        return false;
    };
    // Comparação em tempo constante.
    auth_mac(&shared, nonce, id).verify_slice(&proof).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(n: u8) -> Secret {
        Secret([n; 32])
    }

    #[test]
    fn public_id_bate_com_a_chave_do_snow() {
        let params = "Noise_XX_25519_ChaChaPoly_BLAKE2s".parse().unwrap();
        let pair = snow::Builder::new(params).generate_keypair().unwrap();
        let private: [u8; 32] = pair.private.as_slice().try_into().unwrap();
        assert_eq!(public_id(&Secret(private)), hex_encode(&pair.public));
    }

    #[test]
    fn codigo_tem_formato_e_e_estavel() {
        let code = code_of(&public_id(&secret(1))).unwrap();
        assert_eq!(code.len(), 14);
        assert_eq!(code.split('-').map(str::len).collect::<Vec<_>>(), [4, 4, 4]);
        assert_eq!(code, code_of(&public_id(&secret(1))).unwrap());
        assert_ne!(code, code_of(&public_id(&secret(2))).unwrap());
        assert_eq!(normalize_code(&code), Some(code));
        assert!(code_of("xyz").is_err());
    }

    #[test]
    fn normaliza_o_que_a_pessoa_digita() {
        assert_eq!(
            normalize_code(" abcd-efgh o1il ").as_deref(),
            Some("ABCD-EFGH-0111")
        );
        assert_eq!(normalize_code("ABCD-EFGH"), None);
        assert_eq!(normalize_code("ABCD-EFGH-012U"), None);
    }

    #[test]
    fn os_dois_lados_derivam_a_mesma_chave() {
        let (a, b) = (secret(1), secret(2));
        let ab = pair_key(&a, &public_id(&b)).unwrap();
        assert_eq!(ab, pair_key(&b, &public_id(&a)).unwrap());
        assert_ne!(ab, pair_key(&a, &public_id(&secret(3))).unwrap());
        // Chave nula: o resultado não dependeria de ninguém.
        assert!(pair_key(&a, &"0".repeat(64)).is_err());
    }

    #[test]
    fn nao_abre_com_outro_contexto_nem_adulterado() {
        let key = [7u8; 32];
        let sealed = seal(&key, b"mods", "pack|a|b");
        assert_eq!(open(&key, &sealed, "pack|a|b").unwrap(), b"mods");
        assert_ne!(sealed, seal(&key, b"mods", "pack|a|b"), "nonce repetido");
        assert!(open(&key, &sealed, "pack|b|a").is_err());
        assert!(open(&[8u8; 32], &sealed, "pack|a|b").is_err());
        let mut bytes = seal_bytes(&key, b"mods", "x");
        *bytes.last_mut().unwrap() ^= 1;
        assert!(open_bytes(&key, &bytes, "x").is_err());
        assert!(open_bytes(&key, &[1, 2, 3], "x").is_err());
    }

    #[test]
    fn prova_valida_passa_e_de_outra_chave_falha() {
        let (me, server) = (secret(1), secret(9));
        let answer = proof(&me, &public_id(&server), "n1").unwrap();
        assert!(verify(&server, &public_id(&me), "n1", &answer));
        assert!(!verify(&server, &public_id(&me), "n2", &answer));
        assert!(!verify(&server, &public_id(&secret(2)), "n1", &answer));
        assert!(!verify(&server, &public_id(&me), "n1", "00"));
    }
}
