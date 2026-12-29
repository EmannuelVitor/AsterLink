//! Conexão confiável sobre UDP (KCP), dividindo o soquete com o helo e o STUN.
//! É o que atravessa o furo aberto no roteador.

use kcp::Kcp;
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8; 4] = b"MLK1";
/// Cabe em qualquer caminho, inclusive dentro de VPN.
const MTU: usize = 1200;
/// Segmentos em voo. Sem controle de congestionamento, é isso que limita o envio.
const WINDOW: u16 = 256;
const CHUNK: usize = 32 * 1024;
const CMD_PUSH: u8 = 81;
const FIRST_REPLY: Duration = Duration::from_secs(6);
const IDLE: Duration = Duration::from_secs(30);

type Sessions = Arc<Mutex<HashMap<(SocketAddr, u32), SyncSender<Vec<u8>>>>>;

/// Separa os pacotes de cada conexão que chegam pelo mesmo soquete.
#[derive(Clone)]
pub struct Mux {
    socket: Arc<UdpSocket>,
    sessions: Sessions,
}

struct Output {
    socket: Arc<UdpSocket>,
    remote: SocketAddr,
}

impl Write for Output {
    fn write(&mut self, segment: &[u8]) -> io::Result<usize> {
        let mut packet = Vec::with_capacity(MAGIC.len() + segment.len());
        packet.extend_from_slice(MAGIC);
        packet.extend_from_slice(segment);
        // Pacote perdido é reenviado pelo KCP.
        let _ = self.socket.send_to(&packet, self.remote);
        Ok(segment.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Mux {
    pub fn new(socket: Arc<UdpSocket>) -> Mux {
        // O padrão do Windows (64 KB) perde pacotes em rajada.
        let buffers = socket2::SockRef::from(&*socket);
        let _ = buffers.set_recv_buffer_size(4 << 20);
        let _ = buffers.set_send_buffer_size(4 << 20);
        Mux {
            socket,
            sessions: Sessions::default(),
        }
    }

    pub fn connect(&self, remote: SocketAddr) -> UdpStream {
        let conv = RandomState::new().build_hasher().finish() as u32;
        self.open(remote, conv)
    }

    /// Entrega um pacote que começa com `MAGIC`. Devolve a conexão nova quando é
    /// o primeiro pacote de alguém e `accept` permite.
    pub fn dispatch(&self, from: SocketAddr, packet: &[u8], accept: bool) -> Option<UdpStream> {
        let segment = packet.strip_prefix(MAGIC)?;
        if segment.len() < kcp::KCP_OVERHEAD {
            return None;
        }
        let conv = kcp::get_conv(segment);
        if let Some(inbox) = self.sessions.lock().unwrap().get(&(from, conv)) {
            // Fila cheia: o KCP reenvia.
            let _ = inbox.try_send(segment.to_vec());
            return None;
        }
        let first = segment[4] == CMD_PUSH && segment[12..16] == [0; 4];
        if !(accept && first) {
            return None;
        }
        let stream = self.open(from, conv);
        let _ = self.sessions.lock().unwrap()[&(from, conv)].try_send(segment.to_vec());
        Some(stream)
    }

    fn open(&self, remote: SocketAddr, conv: u32) -> UdpStream {
        let (sender, inbox) = sync_channel(2048);
        self.sessions.lock().unwrap().insert((remote, conv), sender);
        let output = Output {
            socket: self.socket.clone(),
            remote,
        };
        let mut kcp = Kcp::new_stream(conv, output);
        kcp.set_nodelay(true, 10, 2, true);
        kcp.set_wndsize(WINDOW, WINDOW);
        let _ = kcp.set_mtu(MTU);
        let _ = kcp.update(0);
        UdpStream {
            kcp,
            inbox,
            started: Instant::now(),
            heard: false,
            ready: VecDeque::new(),
            sessions: self.sessions.clone(),
            key: (remote, conv),
        }
    }
}

pub struct UdpStream {
    kcp: Kcp<Output>,
    inbox: Receiver<Vec<u8>>,
    started: Instant,
    /// O outro lado já respondeu alguma vez.
    heard: bool,
    ready: VecDeque<u8>,
    sessions: Sessions,
    key: (SocketAddr, u32),
}

impl UdpStream {
    fn deadline(&self) -> Instant {
        Instant::now() + if self.heard { IDLE } else { FIRST_REPLY }
    }

    /// Recebe o que chegou e envia confirmações e reenvios.
    fn pump(&mut self, wait: Duration, deadline: Instant) -> io::Result<()> {
        let first = self.inbox.recv_timeout(wait).ok();
        for segment in first.into_iter().chain(self.inbox.try_iter()) {
            self.heard = true;
            let _ = self.kcp.input(&segment);
        }
        let now = self.started.elapsed().as_millis() as u32;
        self.kcp.update(now).map_err(io::Error::other)?;
        self.kcp.flush().map_err(io::Error::other)?;
        if self.kcp.is_dead_link() || Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "sem resposta pela internet"));
        }
        Ok(())
    }
}

impl Read for UdpStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut deadline = self.deadline();
        while self.ready.is_empty() {
            if let Ok(size) = self.kcp.peeksize() {
                let mut segment = vec![0; size];
                let length = self.kcp.recv(&mut segment).map_err(io::Error::other)?;
                self.ready.extend(&segment[..length]);
                continue;
            }
            let heard = self.heard;
            self.pump(Duration::from_millis(10), deadline)?;
            if heard != self.heard {
                deadline = self.deadline();
            }
        }
        let length = out.len().min(self.ready.len());
        for (slot, byte) in out.iter_mut().zip(self.ready.drain(..length)) {
            *slot = byte;
        }
        Ok(length)
    }
}

impl Write for UdpStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let deadline = self.deadline();
        while self.kcp.wait_snd() > 2 * usize::from(WINDOW) {
            self.pump(Duration::from_millis(5), deadline)?;
        }
        let length = data.len().min(CHUNK);
        self.kcp.send(&data[..length]).map_err(io::Error::other)?;
        Ok(length)
    }

    /// Só volta quando o outro lado confirmou tudo.
    fn flush(&mut self) -> io::Result<()> {
        let mut deadline = self.deadline();
        let mut pending = self.kcp.wait_snd();
        while self.kcp.wait_snd() > 0 {
            self.pump(Duration::from_millis(5), deadline)?;
            if self.kcp.wait_snd() < pending {
                pending = self.kcp.wait_snd();
                deadline = self.deadline();
            }
        }
        Ok(())
    }
}

impl Drop for UdpStream {
    fn drop(&mut self) {
        let _ = self.kcp.flush();
        self.sessions.lock().unwrap().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{Channel, Identity};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    /// Uma ponta: soquete, `Mux` e a thread que entrega os pacotes.
    fn end(on_new: impl Fn(UdpStream) + Send + 'static, stop: Arc<AtomicBool>) -> (Mux, SocketAddr) {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let address = socket.local_addr().unwrap();
        let mux = Mux::new(socket.clone());
        let listener = mux.clone();
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            while !stop.load(Ordering::SeqCst) {
                if let Ok((length, from)) = socket.recv_from(&mut buffer) {
                    if let Some(stream) = listener.dispatch(from, &buffer[..length], true) {
                        on_new(stream);
                    }
                }
            }
        });
        (mux, address)
    }

    /// Caminho ruim: perde um a cada 12 pacotes e troca a ordem de outros.
    fn bad_link(server: SocketAddr, stop: Arc<AtomicBool>) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let address = socket.local_addr().unwrap();
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            let mut client = None;
            let mut held: Option<(Vec<u8>, SocketAddr)> = None;
            let mut count = 0u32;
            while !stop.load(Ordering::SeqCst) {
                let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                    continue;
                };
                let to = if from == server {
                    match client {
                        Some(client) => client,
                        None => continue,
                    }
                } else {
                    client = Some(from);
                    server
                };
                count += 1;
                if count.is_multiple_of(12) {
                    continue;
                }
                if count.is_multiple_of(7) && held.is_none() {
                    held = Some((buffer[..length].to_vec(), to));
                    continue;
                }
                let _ = socket.send_to(&buffer[..length], to);
                if let Some((packet, to)) = held.take() {
                    let _ = socket.send_to(&packet, to);
                }
            }
        });
        address
    }

    #[test]
    fn encrypted_data_survives_loss_and_reordering() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(&tmp.path().join("a")).unwrap();
        let b = Identity::load_or_create(&tmp.path().join("b")).unwrap();
        let stop = Arc::new(AtomicBool::new(false));

        let identity = b.clone();
        let (_server, server_address) = end(
            move |stream| {
                let identity = identity.clone();
                thread::spawn(move || {
                    let mut channel = Channel::accept(stream, &identity).unwrap();
                    let got = channel.recv(1 << 23).unwrap();
                    channel.send(&got).unwrap();
                });
            },
            stop.clone(),
        );
        let path = bad_link(server_address, stop.clone());
        let (client, _) = end(|_| {}, stop.clone());

        let mut channel = Channel::connect(client.connect(path), &a).unwrap();
        assert_eq!(channel.remote, b.id);
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        channel.send(&data).unwrap();
        assert_eq!(channel.recv(1 << 23).unwrap(), data);
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn nobody_answering_fails_quickly() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(&tmp.path().join("a")).unwrap();
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (client, _) = end(|_| {}, stop.clone());
        let started = Instant::now();
        let stream = client.connect(silent.local_addr().unwrap());
        assert!(Channel::connect(stream, &a).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        stop.store(true, Ordering::SeqCst);
    }
}
