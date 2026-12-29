//! Canal criptografado entre dois PCs: Noise XX sobre TCP.
//!
//! Cada quadro é `u16` (tamanho) + texto cifrado. Uma mensagem é um quadro com o
//! tamanho total, seguido de quantos quadros forem precisos.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"modlink/2";
const MAX_FRAME: usize = 65535;
const MAX_PLAIN: usize = MAX_FRAME - 16;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Chave deste PC. A pública, em hexadecimal, é a identidade dele.
#[derive(Clone)]
pub struct Identity {
    private: Vec<u8>,
    pub id: String,
}

impl Identity {
    /// A mesma chave, no formato que o servidor e a cifra usam.
    pub fn secret(&self) -> Result<modlink_proto::Secret> {
        let key = self.private.as_slice().try_into();
        Ok(modlink_proto::Secret(key.context("chave deste PC danificada")?))
    }

    pub fn load_or_create(file: &Path) -> Result<Identity> {
        if let Ok(bytes) = fs::read(file) {
            if bytes.len() == 64 {
                return Ok(Identity {
                    private: bytes[..32].to_vec(),
                    id: hex(&bytes[32..]),
                });
            }
            bail!("arquivo de chave danificado: {}", file.display());
        }
        let pair = snow::Builder::new(PATTERN.parse()?).generate_keypair()?;
        fs::write(file, [pair.private.as_slice(), &pair.public].concat())
            .context("não deu para salvar a chave deste PC")?;
        Ok(Identity {
            private: pair.private,
            id: hex(&pair.public),
        })
    }
}

/// Os dois lados calculam o mesmo código, para conferirem por voz ou mensagem.
pub fn pair_code(a: &str, b: &str) -> String {
    let (first, second) = if a < b { (a, b) } else { (b, a) };
    let digest = Sha256::digest(format!("{first}:{second}").as_bytes());
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}

pub struct Channel<S> {
    stream: S,
    noise: snow::TransportState,
    /// Identidade autenticada do outro lado.
    pub remote: String,
}

fn write_frame(stream: &mut impl Write, data: &[u8]) -> Result<()> {
    let length = u16::try_from(data.len()).map_err(|_| anyhow!("quadro grande demais"))?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(data)?;
    Ok(())
}

fn read_frame(stream: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut length = [0u8; 2];
    stream.read_exact(&mut length).context("conexão encerrada")?;
    let length = usize::from(u16::from_be_bytes(length));
    stream.read_exact(&mut buffer[..length])?;
    Ok(length)
}

impl<S: Read + Write> Channel<S> {
    pub fn connect(stream: S, identity: &Identity) -> Result<Channel<S>> {
        Self::handshake(stream, identity, true)
    }

    pub fn accept(stream: S, identity: &Identity) -> Result<Channel<S>> {
        Self::handshake(stream, identity, false)
    }

    fn handshake(mut stream: S, identity: &Identity, initiator: bool) -> Result<Channel<S>> {
        let builder = snow::Builder::new(PATTERN.parse()?)
            .local_private_key(&identity.private)?
            .prologue(PROLOGUE)?;
        let mut state = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        let mut wire = vec![0u8; MAX_FRAME];
        let mut plain = vec![0u8; MAX_FRAME];
        let mut my_turn = initiator;
        while !state.is_handshake_finished() {
            if my_turn {
                let length = state.write_message(&[], &mut wire)?;
                write_frame(&mut stream, &wire[..length])?;
                stream.flush()?;
            } else {
                let length = read_frame(&mut stream, &mut wire)?;
                state.read_message(&wire[..length], &mut plain)?;
            }
            my_turn = !my_turn;
        }
        let remote = hex(state
            .get_remote_static()
            .ok_or_else(|| anyhow!("o outro lado não se identificou"))?);
        Ok(Channel {
            noise: state.into_transport_mode()?,
            stream,
            remote,
        })
    }

    pub fn send(&mut self, data: &[u8]) -> Result<()> {
        let mut wire = vec![0u8; MAX_FRAME];
        let header = (data.len() as u64).to_be_bytes();
        for chunk in std::iter::once(header.as_slice()).chain(data.chunks(MAX_PLAIN)) {
            let length = self.noise.write_message(chunk, &mut wire)?;
            write_frame(&mut self.stream, &wire[..length])?;
        }
        self.stream.flush()?;
        Ok(())
    }

    /// Recebe uma mensagem de no máximo `max` bytes.
    pub fn recv(&mut self, max: u64) -> Result<Vec<u8>> {
        let mut wire = vec![0u8; MAX_FRAME];
        let mut plain = vec![0u8; MAX_FRAME];
        let length = read_frame(&mut self.stream, &mut wire)?;
        let length = self.noise.read_message(&wire[..length], &mut plain)?;
        let header: [u8; 8] = plain[..length]
            .try_into()
            .map_err(|_| anyhow!("mensagem inválida"))?;
        let total = u64::from_be_bytes(header);
        if total > max {
            bail!("mensagem grande demais");
        }
        // Cresce conforme chega; o tamanho anunciado não reserva memória.
        let mut data = Vec::new();
        while (data.len() as u64) < total {
            let length = read_frame(&mut self.stream, &mut wire)?;
            let length = self.noise.read_message(&wire[..length], &mut plain)?;
            if length == 0 || (data.len() + length) as u64 > total {
                bail!("mensagem inválida");
            }
            data.extend_from_slice(&plain[..length]);
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    #[test]
    fn both_sides_learn_who_they_talk_to_and_big_messages_arrive() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(&tmp.path().join("a.key")).unwrap();
        let b = Identity::load_or_create(&tmp.path().join("b.key")).unwrap();
        assert_eq!(a.id, Identity::load_or_create(&tmp.path().join("a.key")).unwrap().id);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_identity = b.clone();
        let server = thread::spawn(move || {
            let mut channel = Channel::accept(listener.accept().unwrap().0, &server_identity).unwrap();
            let got = channel.recv(1 << 22).unwrap();
            channel.send(&got).unwrap();
            assert!(channel.recv(10).is_err(), "limite de tamanho");
            channel.remote
        });

        let mut channel = Channel::connect(TcpStream::connect(address).unwrap(), &a).unwrap();
        assert_eq!(channel.remote, b.id);
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        channel.send(&big).unwrap();
        assert_eq!(channel.recv(1 << 22).unwrap(), big);
        // O outro lado recusa e fecha: o envio pode ou não terminar antes disso.
        let _ = channel.send(&[0; 100]);
        assert_eq!(server.join().unwrap(), a.id);
    }

    #[test]
    fn pair_code_is_the_same_on_both_sides() {
        assert_eq!(pair_code("aa", "bb"), pair_code("bb", "aa"));
        assert_eq!(pair_code("aa", "bb").len(), 7);
    }
}
