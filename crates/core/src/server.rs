//! A conexão com o servidor: uma linha própria que conecta, prova a identidade,
//! reconecta sozinha e entrega respostas, visões e sinais.

use anyhow::{anyhow, bail, Result};
use modlink_proto::*;
use serde::Serialize;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// Quanto descansar quando não chegou nada.
const POLL: Duration = Duration::from_millis(5);
/// Sem nada indo nem vindo por este tempo, olha menos vezes.
const IDLE_AFTER: Duration = Duration::from_secs(2);
const IDLE_POLL: Duration = Duration::from_millis(50);

fn rest(quiet: Duration) -> Duration {
    if quiet < IDLE_AFTER {
        POLL
    } else {
        IDLE_POLL
    }
}
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "state", content = "message")]
pub enum Status {
    /// Sem endereço de servidor nos ajustes.
    Unset,
    Connecting,
    Online,
    /// A mesma identidade abriu em outro PC.
    Replaced,
    Failed(String),
}

pub(crate) enum Event {
    Status,
    View,
    Signal { from: String, body: String },
    Binary(Vec<u8>),
    Mail(Vec<Letter>),
}

type Handler = Box<dyn Fn(Event) + Send>;
type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

#[derive(Debug)]
struct Address {
    host: String,
    port: u16,
    tls: bool,
    /// A chave de convite, no fim do endereço. Vazia só no servidor de teste.
    key: String,
}

impl Address {
    fn socket_url(&self) -> String {
        let scheme = if self.tls { "wss" } else { "ws" };
        let mut url = format!("{scheme}://{}:{}/ws", self.host, self.port);
        if !self.key.is_empty() {
            url.push('/');
            url.push_str(&self.key);
        }
        url
    }
}

/// `Ok(None)` = vazio. Sem https só dentro deste PC.
fn parse(url: &str) -> Result<Option<Address>> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(None);
    }
    let bad = || anyhow!("use um endereço que comece com https://");
    let (rest, tls) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (rest, true),
        (None, Some(rest)) => (rest, false),
        _ => return Err(bad()),
    };
    let (rest, key) = rest.split_once('/').unwrap_or((rest, ""));
    if rest.is_empty()
        || rest.contains(|c: char| "?#@ ".contains(c))
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(bad());
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| bad())?),
        None => (rest, if tls { 443 } else { 80 }),
    };
    if !tls && host != "127.0.0.1" && host != "localhost" {
        return Err(bad());
    }
    Ok(Some(Address {
        host: host.to_string(),
        port,
        tls,
        key: key.to_string(),
    }))
}

pub(crate) fn check_url(url: &str) -> Result<()> {
    parse(url).map(|_| ())
}

struct Shared {
    url: Mutex<String>,
    /// Muda quando o endereço muda: a conexão atual é largada.
    epoch: AtomicU64,
    running: AtomicBool,
    visible: AtomicBool,
    status: Mutex<Status>,
    view: Mutex<View>,
    out: Mutex<Option<Sender<Message>>>,
    waiting: Mutex<HashMap<u32, Sender<Reply>>>,
    seq: AtomicU32,
}

pub(crate) struct Client {
    shared: Arc<Shared>,
}

enum End {
    Changed,
    Replaced,
}

impl Client {
    pub(crate) fn start(url: String, secret: Secret, handler: Handler) -> Client {
        let status = first_status(&url);
        let shared = Arc::new(Shared {
            url: Mutex::new(url),
            epoch: AtomicU64::new(0),
            running: AtomicBool::new(true),
            visible: AtomicBool::new(true),
            status: Mutex::new(status),
            view: Mutex::new(View::default()),
            out: Mutex::new(None),
            waiting: Mutex::new(HashMap::new()),
            seq: AtomicU32::new(1),
        });
        let state = shared.clone();
        thread::spawn(move || run(state, secret, handler));
        Client { shared }
    }

    pub(crate) fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub(crate) fn view(&self) -> View {
        self.shared.view.lock().unwrap().clone()
    }

    pub(crate) fn friend_online(&self, id: &str) -> bool {
        let view = self.shared.view.lock().unwrap();
        view.friends.iter().any(|f| f.id == id && f.online)
    }

    pub(crate) fn set_url(&self, url: &str) {
        *self.shared.url.lock().unwrap() = url.to_string();
        *self.shared.status.lock().unwrap() = first_status(url);
        // Outro servidor, outras amizades.
        *self.shared.view.lock().unwrap() = View::default();
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        self.shared.visible.store(visible, Ordering::SeqCst);
        self.notify(ClientMsg::Visible { visible });
    }

    fn post(&self, seq: u32, msg: ClientMsg) -> Result<()> {
        let text = serde_json::to_string(&Envelope { seq, msg })?;
        let out = self.shared.out.lock().unwrap();
        out.as_ref()
            .and_then(|o| o.send(Message::text(text)).ok())
            .ok_or_else(|| anyhow!("sem conexão com o servidor"))
    }

    /// Envia sem esperar resposta. Sem conexão, é descartado.
    pub(crate) fn notify(&self, msg: ClientMsg) {
        let _ = self.post(0, msg);
    }

    pub(crate) fn binary(&self, data: Vec<u8>) -> bool {
        let out = self.shared.out.lock().unwrap();
        out.as_ref()
            .is_some_and(|o| o.send(Message::binary(data)).is_ok())
    }

    pub(crate) fn request(&self, msg: ClientMsg) -> Result<Reply> {
        let seq = self.shared.seq.fetch_add(1, Ordering::SeqCst);
        let (sender, reply) = mpsc::channel();
        self.shared.waiting.lock().unwrap().insert(seq, sender);
        if let Err(error) = self.post(seq, msg) {
            self.shared.waiting.lock().unwrap().remove(&seq);
            return Err(error);
        }
        let answer = reply.recv_timeout(REPLY_TIMEOUT);
        self.shared.waiting.lock().unwrap().remove(&seq);
        match answer {
            Ok(Reply::Error { message }) => bail!("{message}"),
            Ok(reply) => Ok(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("o servidor não respondeu"),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("a conexão com o servidor caiu"),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shared.running.store(false, Ordering::SeqCst);
    }
}

fn first_status(url: &str) -> Status {
    if url.trim().is_empty() {
        Status::Unset
    } else {
        Status::Connecting
    }
}

impl Shared {
    fn current(&self, epoch: u64) -> bool {
        self.running.load(Ordering::SeqCst) && self.epoch.load(Ordering::SeqCst) == epoch
    }

    /// Uma conexão antiga não sobrescreve o estado da nova.
    fn set_status(&self, epoch: u64, status: Status, handler: &Handler) {
        let changed = {
            let mut current = self.status.lock().unwrap();
            let changed = self.current(epoch) && *current != status;
            if changed {
                *current = status;
            }
            changed
        };
        if changed {
            handler(Event::Status);
        }
    }

    /// Espera, mas acorda se o endereço mudar ou o app fechar.
    fn pause(&self, epoch: u64, time: Duration) {
        let until = Instant::now() + time;
        while self.current(epoch) && Instant::now() < until {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn run(shared: Arc<Shared>, secret: Secret, handler: Handler) {
    let mut delay = FIRST_RETRY;
    let mut last_epoch = 0;
    while shared.running.load(Ordering::SeqCst) {
        let epoch = shared.epoch.load(Ordering::SeqCst);
        if epoch != last_epoch {
            delay = FIRST_RETRY;
            last_epoch = epoch;
        }
        let url = shared.url.lock().unwrap().clone();
        let address = match parse(&url) {
            Ok(Some(address)) => address,
            Ok(None) => {
                shared.pause(epoch, Duration::from_secs(3600));
                continue;
            }
            Err(error) => {
                shared.set_status(epoch, Status::Failed(error.to_string()), &handler);
                shared.pause(epoch, Duration::from_secs(3600));
                continue;
            }
        };
        let mut connected = false;
        let result = session(&shared, &secret, &address, epoch, &handler, &mut connected);
        *shared.out.lock().unwrap() = None;
        shared.waiting.lock().unwrap().clear();
        if connected {
            delay = FIRST_RETRY;
        }
        match result {
            Ok(End::Changed) => {}
            Ok(End::Replaced) => {
                shared.set_status(epoch, Status::Replaced, &handler);
                while shared.current(epoch) {
                    shared.pause(epoch, Duration::from_secs(3600));
                }
            }
            Err(error) => {
                shared.set_status(epoch, Status::Failed(error.to_string()), &handler);
                shared.pause(epoch, delay);
                delay = (delay * 2).min(LAST_RETRY);
            }
        }
    }
}

fn open(address: &Address) -> Result<Socket> {
    let unreachable = || anyhow!("não deu para falar com o servidor (endereço ou internet?)");
    let stream = (address.host.as_str(), address.port)
        .to_socket_addrs()
        .map_err(|_| unreachable())?
        .find_map(|a| TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).ok())
        .ok_or_else(unreachable)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT * 2))?;
    stream.set_nodelay(true)?;
    let (socket, _) =
        tungstenite::client_tls(address.socket_url(), stream).map_err(|error| match error {
            tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) => {
                match response.status().as_u16() {
                    429 => anyhow!("o servidor atingiu o limite de hoje"),
                    403 => anyhow!("o servidor recusou a chave: peça o endereço completo ao dono"),
                    501 => anyhow!("o dono do servidor ainda não criou a chave de convite"),
                    code => anyhow!("esse endereço não é um servidor do ASTERLINK (HTTP {code})"),
                }
            }
            _ => unreachable(),
        })?;
    Ok(socket)
}

/// Uma leitura com prazo que venceu sem nada. No Windows isso às vezes chega como
/// o erro 997 ("operação sobreposta em andamento"); a conexão continua boa.
fn timed_out(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
        || (cfg!(windows) && error.raw_os_error() == Some(997))
}

/// Lê só o que já chegou. No Windows, uma leitura com prazo
/// (`set_read_timeout`) que vence pode deixar o soquete em estado ruim: a
/// conexão caía ou travava de vez em quando.
fn read_now(socket: &mut Socket) -> tungstenite::Result<Message> {
    let stream = match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => &stream.sock,
        _ => return Err(std::io::Error::from(ErrorKind::Unsupported).into()),
    }
    .try_clone()?;
    stream.set_nonblocking(true)?;
    let message = socket.read();
    // A escrita continua esperando o que precisar.
    stream.set_nonblocking(false)?;
    message
}

/// Um texto recebido: resposta a alguém, visão nova ou sinal.
fn dispatch(shared: &Shared, text: &str, handler: &Handler) {
    match serde_json::from_str(text) {
        Ok(ServerMsg::Reply { seq, reply }) => {
            if let Some(waiting) = shared.waiting.lock().unwrap().remove(&seq) {
                let _ = waiting.send(reply);
            }
        }
        Ok(ServerMsg::View { view }) => {
            *shared.view.lock().unwrap() = view;
            handler(Event::View);
        }
        Ok(ServerMsg::Signal { from, body }) => handler(Event::Signal { from, body }),
        Ok(ServerMsg::Mail { letters }) => handler(Event::Mail(letters)),
        Err(_) => {}
    }
}

/// Pergunta durante a autenticação, antes de a fila de envio existir.
fn ask(shared: &Shared, socket: &mut Socket, msg: ClientMsg, handler: &Handler) -> Result<Reply> {
    let seq = shared.seq.fetch_add(1, Ordering::SeqCst);
    let text = serde_json::to_string(&Envelope { seq, msg })?;
    let lost = || anyhow!("o servidor não aceitou a conexão");
    socket.send(Message::text(text)).map_err(|_| lost())?;
    let started = Instant::now();
    while started.elapsed() < HANDSHAKE_TIMEOUT {
        match socket.read().map_err(|_| lost())? {
            Message::Text(text) => match serde_json::from_str(text.as_str()) {
                Ok(ServerMsg::Reply { seq: got, reply }) if got == seq => {
                    return match reply {
                        Reply::Error { message } => Err(anyhow!("{message}")),
                        reply => Ok(reply),
                    };
                }
                _ => dispatch(shared, text.as_str(), handler),
            },
            Message::Close(_) => break,
            _ => {}
        }
    }
    Err(lost())
}

fn session(
    shared: &Shared,
    secret: &Secret,
    address: &Address,
    epoch: u64,
    handler: &Handler,
    connected: &mut bool,
) -> Result<End> {
    let mut socket = open(address)?;
    let id = public_id(secret);
    let Reply::Challenge { server_key, nonce } =
        ask(shared, &mut socket, ClientMsg::Hello { id }, handler)?
    else {
        bail!("esse endereço não é um servidor do ASTERLINK");
    };
    let proof = proof(secret, &server_key, &nonce)?;
    ask(shared, &mut socket, ClientMsg::Auth { proof }, handler)?;

    let (sender, queue) = mpsc::channel();
    if !shared.visible.load(Ordering::SeqCst) {
        let msg = ClientMsg::Visible { visible: false };
        let _ = sender.send(Message::text(serde_json::to_string(&Envelope {
            seq: 0,
            msg,
        })?));
    }
    if !shared.current(epoch) {
        return Ok(End::Changed);
    }
    *shared.out.lock().unwrap() = Some(sender);
    *connected = true;
    shared.set_status(epoch, Status::Online, handler);
    let silence = Duration::from_millis(STALE_AFTER_MS);
    pump(shared, &mut socket, &queue, epoch, handler, silence)
}

fn pump(
    shared: &Shared,
    socket: &mut Socket,
    queue: &Receiver<Message>,
    epoch: u64,
    handler: &Handler,
    silence: Duration,
) -> Result<End> {
    let lost = || anyhow!("a conexão com o servidor caiu");
    let mut alive = Instant::now();
    // O servidor responde a cada sinal de vida; calado demais, a conexão morreu
    // sem avisar (PC hibernou, Wi-Fi trocou).
    let mut heard = Instant::now();
    let mut busy = Instant::now();
    let mut next = None;
    loop {
        if heard.elapsed() > silence {
            return Err(lost());
        }
        if !shared.current(epoch) {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(End::Changed);
        }
        while let Some(message) = next.take().or_else(|| queue.try_recv().ok()) {
            socket.send(message).map_err(|_| lost())?;
            busy = Instant::now();
        }
        if alive.elapsed() >= Duration::from_millis(ALIVE_EVERY_MS) {
            let msg = ClientMsg::Alive;
            let text = serde_json::to_string(&Envelope { seq: 0, msg })?;
            socket.send(Message::text(text)).map_err(|_| lost())?;
            alive = Instant::now();
        }
        let incoming = read_now(socket);
        if incoming.is_ok() {
            heard = Instant::now();
            busy = heard;
        }
        match incoming {
            Ok(Message::Text(text)) => dispatch(shared, text.as_str(), handler),
            Ok(Message::Binary(data)) => handler(Event::Binary(data.to_vec())),
            Ok(Message::Close(frame)) => {
                return match frame.map(|f| u16::from(f.code)) {
                    Some(CLOSE_REPLACED) => Ok(End::Replaced),
                    _ => Err(anyhow!("o servidor encerrou a conexão")),
                };
            }
            Ok(_) => {}
            // O que sai acorda na hora; o que chega espera no máximo o descanso.
            Err(tungstenite::Error::Io(e)) if timed_out(&e) => {
                next = queue.recv_timeout(rest(busy.elapsed())).ok();
            }
            Err(_) => return Err(lost()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Um servidor que aceita a conexão e nunca mais diz nada, como quando o
    /// PC hiberna ou o Wi-Fi troca.
    #[test]
    fn parado_o_cliente_olha_menos() {
        assert_eq!(rest(Duration::ZERO), POLL);
        assert_eq!(rest(Duration::from_millis(1999)), POLL);
        assert_eq!(rest(Duration::from_secs(2)), Duration::from_millis(50));
    }

    #[test]
    fn conexao_muda_e_percebida() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let held = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            thread::sleep(Duration::from_secs(30));
            drop(held);
        });
        let address = parse(&format!("http://127.0.0.1:{port}")).unwrap().unwrap();
        let mut socket = open(&address).unwrap();

        let (done, result) = mpsc::channel();
        thread::spawn(move || {
            let secret = Secret([7; 32]);
            let client = Client::start(String::new(), secret, Box::new(|_| {}));
            let (_sender, queue) = mpsc::channel();
            let handler: Handler = Box::new(|_| {});
            let silence = Duration::from_millis(500);
            let end = pump(&client.shared, &mut socket, &queue, 0, &handler, silence);
            let _ = done.send(end.is_err());
        });
        assert_eq!(result.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn a_chave_vai_no_fim_do_endereco() {
        let with = parse("https://meu.workers.dev/Abc-123_def456ghi789/")
            .unwrap()
            .unwrap();
        assert_eq!(with.host, "meu.workers.dev");
        assert_eq!(
            with.socket_url(),
            "wss://meu.workers.dev:443/ws/Abc-123_def456ghi789"
        );
        let without = parse("http://127.0.0.1:8787").unwrap().unwrap();
        assert_eq!(without.socket_url(), "ws://127.0.0.1:8787/ws");
        for wrong in [
            "https://meu.workers.dev/a/b",
            "https://meu.workers.dev/com espaco",
            "https://meu.workers.dev/chave?x=1",
            "https://user@meu.workers.dev/chave",
            "https:///chave",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn leitura_que_venceu_nao_derruba() {
        // 997 aparece às vezes no lugar de "tempo esgotado".
        for code in [997, 10035, 10060] {
            assert!(timed_out(&std::io::Error::from_raw_os_error(code)), "{code}");
        }
        assert!(!timed_out(&std::io::Error::from_raw_os_error(10054)));
    }
}
