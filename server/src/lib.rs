//! O servidor na Cloudflare: um Durable Object que guarda em SQLite e passa
//! tudo para as regras de `modlink-hub`. A sessão de cada conexão fica anexada
//! ao WebSocket, então o objeto pode hibernar.

use modlink_hub::{handle, purge, route, Ctx, Input, Output, Route, Session, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use worker::*;

#[event(fetch)]
async fn main(request: Request, env: Env, _context: Context) -> Result<Response> {
    // A chave é um segredo do dono: `npx wrangler secret put CHAVE`.
    let key = env.secret("CHAVE").ok().map(|k| k.to_string());
    match route(&request.path(), key.as_deref()) {
        Route::Connect => {}
        Route::Download => return download(&env, request).await,
        Route::Denied => return Response::error("chave recusada", 403),
        Route::Unconfigured => return Response::error("o dono ainda não criou a chave", 501),
        Route::NotFound => return Response::error("não encontrado", 404),
    }
    let upgrade = request.headers().get("Upgrade")?.unwrap_or_default();
    if !upgrade.eq_ignore_ascii_case("websocket") {
        return Response::error("não encontrado", 404);
    }
    // Um objeto só: todos os amigos precisam se enxergar.
    let hub = env.durable_object("HUB")?.id_from_name("hub")?.get_stub()?;
    hub.fetch_with_request(request).await
}

const INSTALLER: &str = "AsterLink-instalar.exe";

/// Entrega o instalador que o dono colocou em `publico/`. Só chega aqui quem
/// acertou a chave: o Worker responde antes dos arquivos.
async fn download(env: &Env, request: Request) -> Result<Response> {
    let mut url = request.url()?;
    url.set_path(&format!("/{INSTALLER}"));
    let file = env.assets("ASSETS")?.fetch(url.to_string(), None).await?;
    if file.status_code() != 200 {
        return Response::error("o dono ainda não colocou o instalador", 404);
    }
    let headers = file.headers().clone();
    headers.set(
        "content-disposition",
        &format!("attachment; filename=\"{INSTALLER}\""),
    )?;
    headers.set("cache-control", "private, no-store")?;
    Ok(file.with_headers(headers))
}

/// O que sobrevive à hibernação junto com o soquete. `None` = já encerrada.
#[derive(Serialize, Deserialize)]
struct Attachment {
    session: Option<Session>,
}

#[durable_object]
pub struct Hub {
    state: State,
    env: Env,
}

impl DurableObject for Hub {
    fn new(state: State, env: Env) -> Self {
        state
            .storage()
            .sql()
            .exec(
                "CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL)",
                None,
            )
            .expect("não deu para criar a tabela");
        Self { state, env }
    }

    async fn fetch(&self, _request: Request) -> Result<Response> {
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        let mut bytes = [0u8; 4];
        fill(&mut bytes);
        let session = Session::new(u32::from_le_bytes(bytes), now());
        pair.server.serialize_attachment(Attachment {
            session: Some(session),
        })?;
        Response::from_websocket(pair.client)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        match &message {
            WebSocketIncomingMessage::String(text) => self.run(&ws, Input::Text(text)).await,
            WebSocketIncomingMessage::Binary(data) => self.run(&ws, Input::Binary(data)).await,
        }
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        self.run(&ws, Input::Closed).await?;
        // Responder ao fechamento evita que o outro lado veja um erro.
        let _ = ws.close(Some(1000), None::<&str>);
        Ok(())
    }

    async fn websocket_error(&self, ws: WebSocket, _error: Error) -> Result<()> {
        self.run(&ws, Input::Closed).await
    }

    /// Apaga as mensagens de chat que passaram de 3 dias, mesmo com ninguém
    /// conectado.
    async fn alarm(&self) -> Result<Response> {
        let mut store = Sql(self.state.storage().sql());
        if let Some(next) = purge(&mut store, now()) {
            self.wake_at(next).await?;
        }
        Response::ok("")
    }
}

impl Hub {
    async fn wake_at(&self, at_ms: u64) -> Result<()> {
        let wait = Duration::from_millis(at_ms.saturating_sub(now()));
        self.state.storage().set_alarm(wait).await
    }

    async fn run(&self, ws: &WebSocket, input: Input<'_>) -> Result<()> {
        let Some(current) = session_of(ws) else {
            let _ = ws.close(Some(1000), None::<&str>);
            return Ok(());
        };
        let conn = current.conn;
        let mut sockets = HashMap::new();
        let mut sessions = Vec::new();
        for socket in self.state.get_websockets() {
            if let Some(session) = session_of(&socket) {
                sockets.insert(session.conn, socket);
                sessions.push(session);
            }
        }
        // Ao fechar, o soquete pode já não estar na lista.
        if !sockets.contains_key(&conn) {
            sockets.insert(conn, ws.clone());
            sessions.push(current);
        }

        let mut store = Sql(self.state.storage().sql());
        let mut random = |bytes: &mut [u8]| fill(bytes);
        // Opcional: `npx wrangler secret put KLIPY_KEY`.
        let klipy = self.env.secret("KLIPY_KEY").map(|k| k.to_string());
        let klipy = klipy.unwrap_or_default();
        let mut context = Ctx {
            store: &mut store,
            sessions: &mut sessions,
            now_ms: now(),
            random: &mut random,
            klipy: klipy.trim(),
        };
        let outputs = handle(&mut context, conn, input);

        for (id, socket) in &sockets {
            let session = sessions.iter().find(|s| s.conn == *id).cloned();
            // Falha só se o soquete já fechou.
            let _ = socket.serialize_attachment(Attachment { session });
        }
        let mut alarm = None;
        for output in outputs {
            // Um destino que sumiu não impede os outros.
            let _ = match output {
                Output::Text(to, text) => sockets.get(&to).map(|s| s.send_with_str(&text)),
                Output::Binary(to, data) => sockets.get(&to).map(|s| s.send_with_bytes(&data)),
                Output::Close(to, code, reason) => {
                    sockets.get(&to).map(|s| s.close(Some(code), Some(reason)))
                }
                Output::Alarm(at) => {
                    alarm = Some(at);
                    None
                }
            };
        }
        // Todas vencem no mesmo prazo: um despertador já marcado é mais cedo.
        if let Some(at) = alarm {
            if self.state.storage().get_alarm().await?.is_none() {
                self.wake_at(at).await?;
            }
        }
        Ok(())
    }
}

fn session_of(ws: &WebSocket) -> Option<Session> {
    ws.deserialize_attachment::<Attachment>()
        .ok()
        .flatten()
        .and_then(|a| a.session)
}

fn now() -> u64 {
    Date::now().as_millis()
}

fn fill(bytes: &mut [u8]) {
    getrandom::getrandom(bytes).expect("sem fonte de números aleatórios");
}

struct Sql(SqlStorage);

#[derive(Deserialize)]
struct Value {
    v: String,
}

#[derive(Deserialize)]
struct Entry {
    k: String,
    v: String,
}

impl Store for Sql {
    fn get(&self, key: &str) -> Option<String> {
        let rows: Vec<Value> = self
            .0
            .exec("SELECT v FROM kv WHERE k = ?", vec![key.into()])
            .and_then(|cursor| cursor.to_array())
            .expect("falha ao ler o banco");
        rows.into_iter().next().map(|row| row.v)
    }

    fn put(&mut self, key: &str, value: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO kv (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                vec![key.into(), value.into()],
            )
            .map(|_| ())
            .map_err(|error| {
                console_error!("gravação recusada: {error}");
                "o servidor não conseguiu gravar (cota do plano esgotada?)".to_string()
            })
    }

    fn delete(&mut self, key: &str) {
        if let Err(error) = self.0.exec("DELETE FROM kv WHERE k = ?", vec![key.into()]) {
            console_error!("remoção recusada: {error}");
        }
    }

    fn list(&self, prefix: &str) -> Vec<(String, String)> {
        // Intervalo de chaves usa o índice; LIKE leria a tabela inteira.
        let end = format!("{prefix}\u{10FFFF}");
        let rows: Vec<Entry> = self
            .0
            .exec(
                "SELECT k, v FROM kv WHERE k >= ? AND k < ? ORDER BY k",
                vec![prefix.into(), end.into()],
            )
            .and_then(|cursor| cursor.to_array())
            .expect("falha ao ler o banco");
        rows.into_iter().map(|row| (row.k, row.v)).collect()
    }
}
