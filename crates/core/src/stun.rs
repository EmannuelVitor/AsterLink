//! STUN (RFC 5389), só o necessário: perguntar com que endereço este PC aparece
//! na internet.

use std::hash::{BuildHasher, Hasher};
use std::net::{Ipv4Addr, SocketAddr};

/// Servidores públicos. Só veem o IP; nenhum dado do app passa por eles.
pub const SERVERS: [&str; 2] = ["stun.l.google.com:19302", "stun.cloudflare.com:3478"];

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const MAPPED: u16 = 0x0020;

pub type Transaction = [u8; 12];

pub fn transaction() -> Transaction {
    let random = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
            .to_be_bytes()
    };
    let mut id = [0; 12];
    id[..8].copy_from_slice(&random());
    id[8..].copy_from_slice(&random()[..4]);
    id
}

pub fn request(id: &Transaction) -> [u8; 20] {
    let mut packet = [0; 20];
    packet[1] = 1; // Binding Request
    packet[4..8].copy_from_slice(&COOKIE);
    packet[8..].copy_from_slice(id);
    packet
}

pub fn is_response(packet: &[u8]) -> bool {
    packet.len() >= 20 && packet[..2] == [1, 1] && packet[4..8] == COOKIE
}

/// (transação, endereço visto pelo servidor)
pub fn parse(packet: &[u8]) -> Option<(Transaction, SocketAddr)> {
    if !is_response(packet) {
        return None;
    }
    let id = packet[8..20].try_into().ok()?;
    let mut rest = &packet[20..];
    while rest.len() >= 4 {
        let kind = u16::from_be_bytes([rest[0], rest[1]]);
        let length = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
        let value = rest.get(4..4 + length)?;
        if kind == MAPPED && length >= 8 && value[1] == 1 {
            let port = u16::from_be_bytes([value[2] ^ COOKIE[0], value[3] ^ COOKIE[1]]);
            let ip: [u8; 4] = std::array::from_fn(|i| value[4 + i] ^ COOKIE[i]);
            return Some((id, (Ipv4Addr::from(ip), port).into()));
        }
        rest = rest.get(4 + length.div_ceil(4) * 4..)?;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Resposta como a de um servidor de verdade, com um atributo antes.
    fn response(id: &Transaction) -> Vec<u8> {
        let mut packet = vec![1, 1, 0, 20];
        packet.extend(COOKIE);
        packet.extend(id);
        packet.extend([0x80, 0x22, 0, 3, b'a', b'b', b'c', 0]);
        packet.extend([0, 0x20, 0, 8, 0, 1]);
        packet.extend((40000u16 ^ 0x2112).to_be_bytes());
        packet.extend([203 ^ 0x21, 0x12, 113 ^ 0xa4, 9 ^ 0x42]);
        packet
    }

    #[test]
    fn reads_the_public_address() {
        let id = transaction();
        assert_ne!(id, transaction());
        assert!(!is_response(&request(&id)));
        let (got, address) = parse(&response(&id)).unwrap();
        assert_eq!(got, id);
        assert_eq!(address.to_string(), "203.0.113.9:40000");
        assert!(parse(&response(&id)[..30]).is_none());
    }
}
