//! Teste de ponta a ponta contra um servidor de verdade (o de teste, o
//! `wrangler dev` ou o publicado):
//! `cargo run -p modlink-hub --features native --example fumaca http://127.0.0.1:8787`

use modlink_proto::*;
use std::net::TcpStream;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

struct Pc {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    secret: Secret,
    id: String,
    seq: u32,
    view: View,
    mail: Vec<Letter>,
}

impl Pc {
    fn login(url: &str, secret: Secret) -> Pc {
        // A chave vem no fim do endereço, como no app.
        let base = url.trim_end_matches('/').replacen("http", "ws", 1);
        let (scheme, rest) = base.split_once("://").expect("endereço sem http");
        let address = match rest.split_once('/') {
            Some((host, key)) => format!("{scheme}://{host}/ws/{key}"),
            None => format!("{scheme}://{rest}/ws"),
        };
        let (socket, _) = tungstenite::connect(&address).expect("não conectou");
        let id = public_id(&secret);
        let mut pc = Pc {
            socket,
            secret,
            id: id.clone(),
            seq: 0,
            view: View::default(),
            mail: Vec::new(),
        };
        let Reply::Challenge { server_key, nonce } = pc.ask(ClientMsg::Hello { id }) else {
            panic!("sem desafio");
        };
        let proof = proof(&pc.secret, &server_key, &nonce).unwrap();
        assert_eq!(pc.ask(ClientMsg::Auth { proof }), Reply::Ok, "autenticação");
        pc
    }

    fn id_of(secret: [u8; 32]) -> String {
        public_id(&Secret(secret))
    }

    fn ask(&mut self, msg: ClientMsg) -> Reply {
        self.seq += 1;
        let seq = self.seq;
        let text = serde_json::to_string(&Envelope { seq, msg }).unwrap();
        self.socket.send(Message::text(text)).expect("não enviou");
        loop {
            let message = self.socket.read().expect("a conexão caiu");
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str(text.as_str()).expect("resposta ilegível") {
                ServerMsg::Reply { seq: got, reply } if got == seq => return reply,
                ServerMsg::View { view } => self.view = view,
                ServerMsg::Mail { letters } => self.mail.extend(letters),
                _ => {}
            }
        }
    }
}

fn main() {
    let url = std::env::args().nth(1).expect("uso: fumaca <endereço>");
    // Chaves novas a cada vez: o servidor pode já ter dados de outra rodada.
    let secret_b = random_bytes::<32>();
    let mut a = Pc::login(&url, Secret(random_bytes()));
    let mut b = Pc::login(&url, Secret(secret_b));
    println!("autenticou");

    let code = code_of(&b.id).unwrap();
    let found = a.ask(ClientMsg::Lookup { code });
    assert_eq!(found, Reply::Found { id: b.id.clone() });
    let invite = ClientMsg::Invite {
        to: b.id.clone(),
        name: "a".into(),
    };
    assert_eq!(a.ask(invite), Reply::Ok);
    let answer = ClientMsg::Answer {
        from: a.id.clone(),
        accept: true,
        name: "b".into(),
    };
    assert_eq!(b.ask(answer), Reply::Ok);
    assert!(b.view.friends[0].online, "amizade sem presença");
    println!("viraram amigos");

    let slot = hex_encode(&random_bytes::<16>());
    let pack = "x".repeat(3_000_000);
    let publish = ClientMsg::Publish {
        slot: slot.clone(),
        generation: 1,
        pack: pack.clone(),
        wraps: vec![(b.id.clone(), "chave".into())],
    };
    assert_eq!(a.ask(publish), Reply::Ok);
    let fetch = ClientMsg::Fetch {
        owner: a.id.clone(),
        slot: slot.clone(),
    };
    assert_eq!(
        b.ask(fetch.clone()),
        Reply::Pack {
            generation: 1,
            pack
        }
    );
    println!("publicou e baixou 3 MB");

    drop(b);
    let id = hex_encode(&random_bytes::<16>());
    // Servidor antigo não tem chat: pula esta parte.
    if a.view.chat {
        let post = ClientMsg::Post {
            to: Pc::id_of(secret_b),
            id: id.clone(),
            body: "cifrado".into(),
        };
        assert_eq!(a.ask(post), Reply::Ok);
    }
    let mut b = Pc::login(&url, Secret(secret_b));
    if a.view.chat {
        assert_eq!(b.ask(ClientMsg::Alive), Reply::Ok);
        assert_eq!(b.mail.first().map(|l| &l.id), Some(&id), "a mensagem não chegou");
        let got = ClientMsg::Got {
            letters: vec![(a.id.clone(), id)],
        };
        assert_eq!(b.ask(got), Reply::Ok);
        println!("mensagem esperou e chegou; chave do Klipy: {}", !b.view.klipy.is_empty());
    }
    assert_eq!(b.view.friends[0].slots[0].slot, slot, "perdeu o estado");
    println!("reconectou");

    let remove = ClientMsg::Remove {
        friend: a.id.clone(),
    };
    assert_eq!(b.ask(remove), Reply::Ok);
    assert!(matches!(b.ask(fetch), Reply::Error { .. }));
    println!("OK");
}
