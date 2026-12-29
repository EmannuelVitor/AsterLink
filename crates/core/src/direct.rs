//! Atalho direto entre dois PCs: os dois furam o roteador mandando pacotes um
//! ao outro, e o arquivo vai por KCP + Noise, sem passar pelo servidor.

use crate::link::{Channel, Identity};
use crate::stun;
use crate::udp::{Mux, UdpStream, MAGIC};
use anyhow::{anyhow, bail, Result};
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Prazo para os dois se acharem. Passou disso, não há caminho.
pub(crate) const GIVE_UP: Duration = Duration::from_secs(5);
const PUNCH: &[u8; 4] = b"MLKP";
const EVERY: Duration = Duration::from_millis(200);
const STUN_WAIT: Duration = Duration::from_secs(1);

/// Endereços IPv4 deste PC na rede local ou VPN.
fn local_ipv4s() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() && !v4.ip.is_link_local() => {
                Some(v4.ip)
            }
            _ => None,
        })
        .collect()
}

/// Um soquete para uma transferência, e por onde o outro pode tentar chegar.
pub(crate) struct Endpoint {
    socket: Arc<UdpSocket>,
    pub(crate) candidates: Vec<SocketAddr>,
}

impl Endpoint {
    /// Abre o soquete e pergunta aos servidores STUN como ele aparece de fora.
    pub(crate) fn open(servers: &[String]) -> Result<Endpoint> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        let port = socket.local_addr()?.port();
        let mut candidates: Vec<SocketAddr> = local_ipv4s()
            .into_iter()
            .map(|ip| SocketAddr::from((ip, port)))
            .collect();
        let mut asked = Vec::new();
        for server in servers {
            let address = server
                .to_socket_addrs()
                .ok()
                .and_then(|mut a| a.find(SocketAddr::is_ipv4));
            if let Some(address) = address {
                let id = stun::transaction();
                if socket.send_to(&stun::request(&id), address).is_ok() {
                    asked.push(id);
                }
            }
        }
        let deadline = Instant::now() + STUN_WAIT;
        let mut buffer = [0; 512];
        while !asked.is_empty() && Instant::now() < deadline {
            let Ok((length, _)) = socket.recv_from(&mut buffer) else {
                continue;
            };
            let Some((id, address)) = stun::parse(&buffer[..length]) else {
                continue;
            };
            if let Some(position) = asked.iter().position(|a| *a == id) {
                asked.remove(position);
                if !candidates.contains(&address) {
                    candidates.push(address);
                }
            }
        }
        Ok(Endpoint {
            socket: Arc::new(socket),
            candidates,
        })
    }

    /// Manda pacotes aos candidatos do outro até chegar um dele. Devolve o
    /// endereço que funcionou.
    pub(crate) fn punch(
        &self,
        token: &str,
        peers: &[SocketAddr],
        deadline: Instant,
    ) -> Result<SocketAddr> {
        let hello = [PUNCH.as_slice(), token.as_bytes()].concat();
        let peers: Vec<SocketAddr> = peers.iter().copied().take(16).collect();
        let mut next = Instant::now();
        let mut buffer = [0; 2048];
        while Instant::now() < deadline {
            if Instant::now() >= next {
                for peer in &peers {
                    let _ = self.socket.send_to(&hello, peer);
                }
                next = Instant::now() + EVERY;
            }
            let Ok((length, from)) = self.socket.recv_from(&mut buffer) else {
                continue;
            };
            let packet = &buffer[..length];
            // Um pacote KCP antes do nosso furo: o outro já nos achou.
            if packet == hello || packet.starts_with(MAGIC) {
                let _ = self.socket.send_to(&hello, from);
                return Ok(from);
            }
        }
        bail!("não achei um caminho direto até o outro PC")
    }

    /// Passa a ler o soquete numa linha própria, separando as conexões.
    fn listen(&self, token: &str, accept: bool, new: Sender<UdpStream>) -> (Mux, Stop) {
        let mux = Mux::new(self.socket.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let hello = [PUNCH.as_slice(), token.as_bytes()].concat();
        let (socket, reader, stopped) = (self.socket.clone(), mux.clone(), stop.clone());
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            while !stopped.load(Ordering::SeqCst) {
                let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                    continue;
                };
                let packet = &buffer[..length];
                if packet == hello {
                    // O outro ainda não recebeu o nosso.
                    if accept {
                        let _ = socket.send_to(&hello, from);
                    }
                } else if let Some(stream) = reader.dispatch(from, packet, accept) {
                    let _ = new.send(stream);
                }
            }
        });
        (mux, Stop(stop))
    }

    /// Quem pediu: abre a conexão, confere quem é e recebe os dados.
    /// Devolve também quanto levou até a conexão ficar pronta.
    pub(crate) fn receive(
        &self,
        token: &str,
        peer: SocketAddr,
        identity: &Identity,
        owner: &str,
        max: u64,
        started: Instant,
    ) -> Result<(Vec<u8>, Duration)> {
        let (new, _) = mpsc::channel();
        let (mux, _stop) = self.listen(token, false, new);
        let mut channel = Channel::connect(mux.connect(peer), identity)?;
        if channel.remote != owner {
            bail!("quem respondeu não é o amigo");
        }
        let ready = started.elapsed();
        Ok((channel.recv(max)?, ready))
    }

    /// O dono: espera a conexão do amigo e entrega os dados só a ele.
    pub(crate) fn serve(
        &self,
        token: &str,
        identity: &Identity,
        friend: &str,
        data: &[u8],
    ) -> Result<()> {
        let (new, streams): (_, Receiver<UdpStream>) = mpsc::channel();
        let (_mux, _stop) = self.listen(token, true, new);
        let deadline = Instant::now() + GIVE_UP;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let stream = streams
                .recv_timeout(left)
                .map_err(|_| anyhow!("o amigo não abriu a conexão"))?;
            let Ok(mut channel) = Channel::accept(stream, identity) else {
                continue;
            };
            if channel.remote == friend {
                return channel.send(data);
            }
        }
        bail!("o amigo não abriu a conexão")
    }
}

/// Para a linha de leitura quando a transferência acaba.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_caminho_desiste_em_5s() {
        let endpoint = Endpoint::open(&[]).unwrap();
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let started = Instant::now();
        let result = endpoint.punch("x", &[silent.local_addr().unwrap()], started + GIVE_UP);
        assert!(result.is_err());
        assert!((5..7).contains(&started.elapsed().as_secs()));
    }
}
