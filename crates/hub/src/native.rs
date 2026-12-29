//! Servidor de teste: as mesmas regras do Worker, em memória, no próprio PC.

use crate::{handle, Ctx, Input, MemoryStore, Output, Session, Store};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::CloseFrame;
use tungstenite::{Message, WebSocket};

enum Command {
    Send(Message),
    Close(u16, &'static str),
    /// Simula a rede caindo: fecha sem avisar.
    Drop,
}

#[derive(Default)]
struct Shared {
    store: MemoryStore,
    sessions: Vec<Session>,
    peers: HashMap<u32, Sender<Command>>,
    next: u32,
    klipy: String,
}

pub struct TestServer {
    port: u16,
    shared: Arc<Mutex<Shared>>,
    running: Arc<AtomicBool>,
}

impl TestServer {
    /// `0` = o sistema escolhe a porta.
    pub fn start(port: u16) -> io::Result<TestServer> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let running = Arc::new(AtomicBool::new(true));
        let (state, alive) = (shared.clone(), running.clone());
        let started = Instant::now();
        thread::spawn(move || {
            while alive.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (state, alive) = (state.clone(), alive.clone());
                        thread::spawn(move || serve(stream, state, alive, started));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Ok(TestServer {
            port,
            shared,
            running,
        })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Para os testes agirem como um servidor mal-intencionado.
    pub fn put(&self, key: &str, value: &str) {
        let _ = Store::put(&mut self.shared.lock().unwrap().store, key, value);
    }

    /// Como o segredo `KLIPY_KEY` do Worker.
    pub fn set_klipy(&self, key: &str) {
        self.shared.lock().unwrap().klipy = key.to_string();
    }

    /// Quantas entradas o servidor guarda com esse começo.
    pub fn count(&self, prefix: &str) -> usize {
        self.shared.lock().unwrap().store.list(prefix).len()
    }

    pub fn drop_connections(&self) {
        for peer in self.shared.lock().unwrap().peers.values() {
            let _ = peer.send(Command::Drop);
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.drop_connections();
    }
}

/// No Windows, uma leitura com prazo vencido às vezes chega como o erro 997.
fn timed_out(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
        || (cfg!(windows) && error.raw_os_error() == Some(997))
}

fn process(state: &Mutex<Shared>, conn: u32, input: Input, started: Instant) {
    let mut shared = state.lock().unwrap();
    let Shared {
        store,
        sessions,
        peers,
        klipy,
        ..
    } = &mut *shared;
    let mut random = |bytes: &mut [u8]| {
        bytes.copy_from_slice(&modlink_proto::random_bytes::<32>()[..bytes.len()]);
    };
    let mut ctx = Ctx {
        store,
        sessions,
        now_ms: started.elapsed().as_millis() as u64,
        random: &mut random,
        klipy,
    };
    for output in handle(&mut ctx, conn, input) {
        let (target, command) = match output {
            Output::Text(c, text) => (c, Command::Send(Message::text(text))),
            Output::Binary(c, data) => (c, Command::Send(Message::binary(data))),
            Output::Close(c, code, reason) => (c, Command::Close(code, reason)),
            // O servidor de teste não dorme: apaga quando alguém fala com ele.
            Output::Alarm(_) => continue,
        };
        if let Some(peer) = peers.get(&target) {
            let _ = peer.send(command);
        }
    }
}

fn serve(stream: TcpStream, state: Arc<Mutex<Shared>>, running: Arc<AtomicBool>, started: Instant) {
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let Ok(mut socket) = tungstenite::accept(stream) else {
        return;
    };
    let (sender, commands) = mpsc::channel();
    let conn = {
        let mut shared = state.lock().unwrap();
        shared.next += 1;
        let conn = shared.next;
        let now = started.elapsed().as_millis() as u64;
        shared.sessions.push(Session::new(conn, now));
        shared.peers.insert(conn, sender);
        conn
    };
    'connection: while running.load(Ordering::SeqCst) {
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Send(message) => {
                    if socket.send(message).is_err() {
                        break 'connection;
                    }
                }
                Command::Close(code, reason) => {
                    close(&mut socket, code, reason);
                    break 'connection;
                }
                Command::Drop => break 'connection,
            }
        }
        let _ = socket.get_ref().set_nonblocking(true);
        let incoming = socket.read();
        let _ = socket.get_ref().set_nonblocking(false);
        match incoming {
            Ok(Message::Text(text)) => process(&state, conn, Input::Text(text.as_str()), started),
            Ok(Message::Binary(data)) => process(&state, conn, Input::Binary(&data), started),
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if timed_out(&e) => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(_) => break,
        }
    }
    state.lock().unwrap().peers.remove(&conn);
    process(&state, conn, Input::Closed, started);
}

fn close(socket: &mut WebSocket<TcpStream>, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: reason.into(),
    };
    let _ = socket.close(Some(frame));
    let _ = socket.flush();
    // Dá tempo de o outro lado ler o motivo antes de o soquete sumir.
    let until = Instant::now() + Duration::from_millis(300);
    let _ = socket.get_ref().set_nonblocking(true);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
        match socket.read() {
            Err(tungstenite::Error::Io(e))
                if timed_out(&e) => {}
            Err(_) => break,
            Ok(_) => {}
        }
    }
}
