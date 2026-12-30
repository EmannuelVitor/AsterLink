use super::*;

struct Hub {
    store: MemoryStore,
    sessions: Vec<Session>,
    now: u64,
    next: u32,
    seed: u8,
    klipy: String,
    /// Tudo o que o servidor mandou e ainda não foi conferido.
    log: Vec<Output>,
}

#[derive(Clone)]
struct Pc {
    conn: u32,
    id: String,
}

fn secret(n: u8) -> Secret {
    Secret([n; 32])
}

impl Hub {
    fn new() -> Hub {
        Hub {
            store: MemoryStore::default(),
            sessions: Vec::new(),
            now: 1_000,
            next: 0,
            seed: 100,
            klipy: String::new(),
            log: Vec::new(),
        }
    }

    fn input(&mut self, conn: u32, input: Input) -> Vec<Output> {
        let seed = &mut self.seed;
        let mut random = |bytes: &mut [u8]| {
            *seed = seed.wrapping_add(1);
            bytes.fill(*seed);
        };
        let mut ctx = Ctx {
            store: &mut self.store,
            sessions: &mut self.sessions,
            now_ms: self.now,
            random: &mut random,
            klipy: &self.klipy,
        };
        let out = handle(&mut ctx, conn, input);
        self.log.extend(out.clone());
        out
    }

    fn open(&mut self) -> u32 {
        self.next += 1;
        self.sessions.push(Session::new(self.next, self.now));
        self.next
    }

    fn send(&mut self, conn: u32, msg: ClientMsg) -> Reply {
        let text = serde_json::to_string(&Envelope { seq: 7, msg }).unwrap();
        let out = self.input(conn, Input::Text(&text));
        out.iter()
            .find_map(|o| match o {
                Output::Text(c, t) if *c == conn => match serde_json::from_str(t).unwrap() {
                    ServerMsg::Reply { seq: 7, reply } => Some(reply),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_else(|| panic!("sem resposta: {out:?}"))
    }

    fn login(&mut self, n: u8) -> Pc {
        let conn = self.open();
        let secret = secret(n);
        let id = public_id(&secret);
        let Reply::Challenge { server_key, nonce } =
            self.send(conn, ClientMsg::Hello { id: id.clone() })
        else {
            panic!("sem desafio");
        };
        let proof = proof(&secret, &server_key, &nonce).unwrap();
        assert_eq!(self.send(conn, ClientMsg::Auth { proof }), Reply::Ok);
        Pc { conn, id }
    }

    /// A última visão que o servidor mandou a essa conexão.
    fn view(&self, pc: &Pc) -> View {
        self.log
            .iter()
            .rev()
            .find_map(|o| match o {
                Output::Text(c, t) if *c == pc.conn => match serde_json::from_str(t).unwrap() {
                    ServerMsg::View { view } => Some(view),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_default()
    }

    fn invite(&mut self, from: &Pc, to: &Pc) -> Reply {
        let name = format!("nome-de-{}", from.conn);
        self.send(
            from.conn,
            ClientMsg::Invite {
                to: to.id.clone(),
                name,
            },
        )
    }

    fn friends(&mut self, a: &Pc, b: &Pc) {
        assert_eq!(self.invite(a, b), Reply::Ok);
        let answer = ClientMsg::Answer {
            from: a.id.clone(),
            accept: true,
            name: "nome".into(),
        };
        assert_eq!(self.send(b.conn, answer), Reply::Ok);
    }

    fn publish(&mut self, owner: &Pc, slot: &str, generation: u64, readers: &[&Pc]) -> Reply {
        let msg = ClientMsg::Publish {
            slot: slot.into(),
            generation,
            pack: format!("cifrado-{generation}"),
            wraps: readers
                .iter()
                .map(|r| (r.id.clone(), "chave".to_string()))
                .collect(),
        };
        self.send(owner.conn, msg)
    }
}

fn error(reply: Reply) -> String {
    match reply {
        Reply::Error { message } => message,
        other => panic!("esperava erro, veio {other:?}"),
    }
}

const SLOT: &str = "00112233445566778899aabbccddeeff";

fn slot(n: usize) -> String {
    format!("{n:032x}")
}

#[test]
fn recusa_quem_nao_provou_a_chave() {
    let mut hub = Hub::new();
    let victim = hub.login(1);

    let conn = hub.open();
    let out = hub.input(
        conn,
        Input::Text(r#"{"seq":1,"msg":{"t":"lookup","code":"x"}}"#),
    );
    assert!(matches!(out.as_slice(), [Output::Close(c, CLOSE_PROTOCOL, _)] if *c == conn));

    // Diz ser a vítima, mas não tem a chave dela.
    let conn = hub.open();
    let Reply::Challenge { server_key, nonce } = hub.send(
        conn,
        ClientMsg::Hello {
            id: victim.id.clone(),
        },
    ) else {
        panic!("sem desafio");
    };
    let proof = proof(&secret(2), &server_key, &nonce).unwrap();
    let text = serde_json::to_string(&Envelope {
        seq: 2,
        msg: ClientMsg::Auth { proof },
    })
    .unwrap();
    let out = hub.input(conn, Input::Text(&text));
    assert!(out
        .iter()
        .any(|o| matches!(o, Output::Close(c, CLOSE_PROTOCOL, _) if *c == conn)));
    // A conexão verdadeira continua.
    assert!(hub.sessions.iter().any(|s| s.conn == victim.conn));
}

#[test]
fn pedido_espera_o_outro_conectar() {
    let mut hub = Hub::new();
    let b = hub.login(2);
    hub.input(b.conn, Input::Closed);
    let a = hub.login(1);

    let code = code_of(&b.id).unwrap();
    assert_eq!(
        hub.send(a.conn, ClientMsg::Lookup { code }),
        Reply::Found { id: b.id.clone() }
    );
    assert_eq!(hub.invite(&a, &b), Reply::Ok);
    assert_eq!(hub.view(&a).outgoing, std::slice::from_ref(&b.id));

    let b = hub.login(2);
    let incoming = hub.view(&b).incoming;
    assert_eq!(incoming[0].id, a.id);
    assert_eq!(incoming[0].name, format!("nome-de-{}", a.conn));
}

#[test]
fn pedidos_cruzados_viram_amizade() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    assert_eq!(hub.invite(&a, &b), Reply::Ok);
    assert_eq!(hub.invite(&b, &a), Reply::Ok);
    let (va, vb) = (hub.view(&a), hub.view(&b));
    assert_eq!(va.friends[0].id, b.id);
    assert_eq!(va.friends[0].name, format!("nome-de-{}", b.conn));
    assert_eq!(vb.friends[0].name, format!("nome-de-{}", a.conn));
    assert!(va.friends[0].online && vb.friends[0].online);
    assert!(va.incoming.is_empty() && va.outgoing.is_empty());
}

#[test]
fn estranho_nao_le_nem_sinaliza() {
    let mut hub = Hub::new();
    let (a, b, stranger) = (hub.login(1), hub.login(2), hub.login(3));
    hub.friends(&a, &b);
    assert_eq!(hub.publish(&a, SLOT, 1, &[&b]), Reply::Ok);

    let fetch = ClientMsg::Fetch {
        owner: a.id.clone(),
        slot: SLOT.into(),
    };
    assert_eq!(
        hub.send(b.conn, fetch.clone()),
        Reply::Pack {
            generation: 1,
            pack: "cifrado-1".into()
        }
    );
    error(hub.send(stranger.conn, fetch));
    error(hub.send(
        stranger.conn,
        ClientMsg::Signal {
            to: a.id.clone(),
            body: "x".into(),
        },
    ));
    // Também não dá para publicar para quem não é amigo.
    error(hub.publish(&a, SLOT, 2, &[&stranger]));
    assert!(hub.view(&stranger).friends.is_empty());

    let before = hub.log.len();
    assert_eq!(
        hub.send(
            b.conn,
            ClientMsg::Signal {
                to: a.id.clone(),
                body: "oi".into()
            }
        ),
        Reply::Ok
    );
    let forwarded = serde_json::to_string(&ServerMsg::Signal {
        from: b.id.clone(),
        body: "oi".into(),
    })
    .unwrap();
    assert!(hub.log[before..].contains(&Output::Text(a.conn, forwarded)));
}

#[test]
fn binario_so_entre_amigos() {
    let mut hub = Hub::new();
    let (a, b, stranger) = (hub.login(1), hub.login(2), hub.login(3));
    hub.friends(&a, &b);
    let frame = |to: &Pc| [&key_from_hex(&to.id).unwrap()[..], b"pedaco"].concat();
    let out = hub.input(a.conn, Input::Binary(&frame(&b)));
    let expected = [&key_from_hex(&a.id).unwrap()[..], b"pedaco"].concat();
    assert_eq!(out, [Output::Binary(b.conn, expected)]);
    assert!(hub
        .input(stranger.conn, Input::Binary(&frame(&b)))
        .is_empty());
}

#[test]
fn publicar_avisa_os_amigos_e_recusa_geracao_velha() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    assert_eq!(hub.publish(&a, SLOT, 2, &[&b]), Reply::Ok);
    let slots = hub.view(&b).friends[0].slots.clone();
    assert_eq!(
        slots,
        [ViewSlot {
            slot: SLOT.into(),
            generation: 2,
            wrap: "chave".into()
        }]
    );
    assert_eq!(hub.view(&a).mine[0].readers, std::slice::from_ref(&b.id));

    error(hub.publish(&a, SLOT, 2, &[&b]));
    error(hub.publish(&a, SLOT, 1, &[&b]));
    assert_eq!(
        hub.send(a.conn, ClientMsg::Unpublish { slot: SLOT.into() }),
        Reply::Ok
    );
    assert!(hub.view(&b).friends[0].slots.is_empty());
    assert!(hub.store.list("part:").is_empty() && hub.store.list("wrap:").is_empty());
}

#[test]
fn pacote_grande_e_guardado_em_pedacos_e_volta_inteiro() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    let pack: String = "abcdefgh".repeat(400_000);
    let msg = ClientMsg::Publish {
        slot: SLOT.into(),
        generation: 1,
        pack: pack.clone(),
        wraps: vec![(b.id.clone(), "chave".into())],
    };
    assert_eq!(hub.send(a.conn, msg), Reply::Ok);
    assert!(hub
        .store
        .list("part:")
        .iter()
        .all(|(_, v)| v.len() <= 1024 * 1024));
    let fetch = ClientMsg::Fetch {
        owner: a.id.clone(),
        slot: SLOT.into(),
    };
    assert_eq!(
        hub.send(b.conn, fetch),
        Reply::Pack {
            generation: 1,
            pack
        }
    );
}

#[test]
fn remover_apaga_o_acesso_na_hora() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    hub.publish(&a, SLOT, 1, &[&b]);
    assert_eq!(
        hub.send(
            a.conn,
            ClientMsg::Remove {
                friend: b.id.clone()
            }
        ),
        Reply::Ok
    );
    assert!(hub.view(&a).friends.is_empty() && hub.view(&b).friends.is_empty());
    error(hub.send(
        b.conn,
        ClientMsg::Fetch {
            owner: a.id.clone(),
            slot: SLOT.into(),
        },
    ));
    assert!(hub.view(&a).mine[0].readers.is_empty());
}

#[test]
fn segunda_conexao_derruba_a_primeira() {
    let mut hub = Hub::new();
    let first = hub.login(1);
    let before = hub.log.len();
    let second = hub.login(1);
    assert!(hub.log[before..]
        .iter()
        .any(|o| matches!(o, Output::Close(c, CLOSE_REPLACED, _) if *c == first.conn)));
    assert_eq!(
        hub.sessions
            .iter()
            .filter(|s| s.id.as_ref() == Some(&second.id))
            .count(),
        1
    );
}

#[test]
fn presenca_some_aos_90s_e_no_invisivel() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);

    assert_eq!(
        hub.send(b.conn, ClientMsg::Visible { visible: false }),
        Reply::Ok
    );
    assert!(!hub.view(&a).friends[0].online);
    error(hub.send(
        a.conn,
        ClientMsg::Signal {
            to: b.id.clone(),
            body: "x".into(),
        },
    ));
    hub.send(b.conn, ClientMsg::Visible { visible: true });
    assert!(hub.view(&a).friends[0].online);

    // Só A dá sinal de vida; aos 90 s B já não conta.
    hub.now += 60_000;
    hub.send(a.conn, ClientMsg::Alive);
    assert!(hub.view(&a).friends[0].online);
    hub.now += 31_000;
    hub.send(a.conn, ClientMsg::Alive);
    assert!(!hub.view(&a).friends[0].online);
    assert!(hub
        .log
        .iter()
        .any(|o| matches!(o, Output::Close(c, CLOSE_STALE, _) if *c == b.conn)));
}

#[test]
fn limite_de_amigos() {
    let mut hub = Hub::new();
    let me = hub.login(1);
    for n in 0..MAX_FRIENDS as u8 {
        let other = hub.login(10 + n);
        hub.friends(&me, &other);
    }
    let extra = hub.login(200);
    error(hub.invite(&me, &extra));
    // Quem está cheio também não entra por um pedido de fora.
    assert_eq!(hub.invite(&extra, &me), Reply::Ok);
    let answer = ClientMsg::Answer {
        from: extra.id.clone(),
        accept: true,
        name: "n".into(),
    };
    error(hub.send(me.conn, answer));
}

#[test]
fn limites_de_pedidos_modpacks_mensagens_e_tamanho() {
    let mut hub = Hub::new();
    let me = hub.login(1);
    for n in 0..MAX_PENDING as u8 {
        let other = hub.login(10 + n);
        assert_eq!(hub.invite(&other, &me), Reply::Ok);
    }
    let late = hub.login(200);
    error(hub.invite(&late, &me));

    for n in 0..10 {
        assert_eq!(hub.publish(&late, &slot(n), 1, &[]), Reply::Ok);
    }
    error(hub.publish(&late, &slot(10), 1, &[]));
    let big = ClientMsg::Publish {
        slot: slot(0),
        generation: 2,
        pack: "a".repeat(MAX_PACK_TEXT + 1),
        wraps: Vec::new(),
    };
    error(hub.send(late.conn, big));
    error(hub.publish(&late, "../etc", 1, &[]));

    let chatty = hub.login(201);
    // Hello e Auth já contaram duas.
    for _ in 0..298 {
        hub.send(chatty.conn, ClientMsg::Alive);
    }
    let text = serde_json::to_string(&Envelope {
        seq: 1,
        msg: ClientMsg::Alive,
    })
    .unwrap();
    let out = hub.input(chatty.conn, Input::Text(&text));
    assert!(out
        .iter()
        .any(|o| matches!(o, Output::Close(_, CLOSE_FLOOD, _))));
}

#[test]
fn invisivel_recebe_so_de_quem_ele_chamou() {
    let mut hub = Hub::new();
    let (a, b, c) = (hub.login(1), hub.login(2), hub.login(3));
    hub.friends(&a, &b);
    hub.friends(&a, &c);
    hub.send(a.conn, ClientMsg::Visible { visible: false });
    let signal = |to: &Pc| ClientMsg::Signal {
        to: to.id.clone(),
        body: "x".into(),
    };
    let frame = |to: &Pc| [&key_from_hex(&to.id).unwrap()[..], b"pedaco"].concat();

    // Sem ter chamado ninguém, continua parecendo desligado.
    error(hub.send(b.conn, signal(&a)));
    assert!(hub.input(b.conn, Input::Binary(&frame(&a))).is_empty());

    // Quem ele chamou consegue responder; os outros, não.
    assert_eq!(hub.send(a.conn, signal(&b)), Reply::Ok);
    assert_eq!(hub.send(b.conn, signal(&a)), Reply::Ok);
    assert_eq!(hub.input(b.conn, Input::Binary(&frame(&a))).len(), 1);
    error(hub.send(c.conn, signal(&a)));
    assert!(hub.input(c.conn, Input::Binary(&frame(&a))).is_empty());
}

#[test]
fn so_entra_com_a_chave() {
    use crate::{route, Route};
    const KEY: Option<&str> = Some("chave-de-teste-123456");
    assert_eq!(route("/ws/chave-de-teste-123456", KEY), Route::Connect);
    assert_eq!(route("/baixar/chave-de-teste-123456", KEY), Route::Download);
    assert_eq!(route("/ws", KEY), Route::Denied);
    assert_eq!(route("/ws/chave-errada-000000000", KEY), Route::Denied);
    assert_eq!(route("/ws/chave-de-teste-12345", KEY), Route::Denied);
    assert_eq!(route("/baixar", KEY), Route::Denied);
    assert_eq!(route("/", KEY), Route::NotFound);
    assert_eq!(route("/AsterLink-instalar.exe", KEY), Route::NotFound);
    // Sem chave configurada o servidor fica fechado, não aberto.
    assert_eq!(route("/ws", None), Route::Unconfigured);
    assert_eq!(route("/ws/qualquer", Some("")), Route::Unconfigured);
    assert_eq!(route("/ws/curta", Some("curta")), Route::Unconfigured);
}

/* ---------- chat ---------- */

fn letter(n: usize) -> String {
    format!("{n:032x}")
}

impl Hub {
    fn post(&mut self, from: &Pc, to: &Pc, n: usize) -> Reply {
        let msg = ClientMsg::Post {
            to: to.id.clone(),
            id: letter(n),
            body: format!("cifrado-{n}"),
        };
        self.send(from.conn, msg)
    }

    /// As mensagens entregues a essa conexão desde `since`.
    fn mail(&self, pc: &Pc, since: usize) -> Vec<Letter> {
        self.log[since..]
            .iter()
            .filter_map(|o| match o {
                Output::Text(c, t) if *c == pc.conn => match serde_json::from_str(t).unwrap() {
                    ServerMsg::Mail { letters } => Some(letters),
                    _ => None,
                },
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn got(&mut self, pc: &Pc, letters: &[Letter]) {
        let letters = letters.iter().map(|l| (l.from.clone(), l.id.clone()));
        let msg = ClientMsg::Got {
            letters: letters.collect(),
        };
        assert_eq!(self.send(pc.conn, msg), Reply::Ok);
    }

    fn held(&self) -> usize {
        self.store.list("mail:").len()
    }

    fn offline(&mut self, n: u8) -> Pc {
        let pc = self.login(n);
        self.input(pc.conn, Input::Closed);
        pc
    }
}

#[test]
fn mensagem_espera_o_amigo_e_some_quando_ele_confirma() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    hub.input(b.conn, Input::Closed);
    assert_eq!(hub.post(&a, &b, 1), Reply::Ok);
    assert_eq!(hub.held(), 1);

    hub.now += 5_000;
    let since = hub.log.len();
    let b = hub.login(2);
    let letters = hub.mail(&b, since);
    assert_eq!(
        letters,
        [Letter {
            from: a.id.clone(),
            id: letter(1),
            body: "cifrado-1".into(),
            age_ms: 5_000,
        }]
    );
    hub.got(&b, &letters);
    assert_eq!(hub.held(), 0, "entregue e confirmada: o servidor apaga");

    hub.input(b.conn, Input::Closed);
    let since = hub.log.len();
    let b = hub.login(2);
    assert!(hub.mail(&b, since).is_empty());
}

#[test]
fn quem_esta_conectado_recebe_na_hora_mesmo_invisivel() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    hub.send(b.conn, ClientMsg::Visible { visible: false });
    let since = hub.log.len();
    assert_eq!(hub.post(&a, &b, 1), Reply::Ok);
    assert_eq!(hub.mail(&b, since).len(), 1);
    let alarm = Output::Alarm(hub.now + MAIL_TTL_MS);
    assert!(hub.log[since..].contains(&alarm), "marcou a hora de apagar");
}

#[test]
fn mensagem_so_entre_amigos_e_ninguem_apaga_a_dos_outros() {
    let mut hub = Hub::new();
    let (a, b, c) = (hub.login(1), hub.login(2), hub.login(3));
    hub.friends(&a, &b);
    error(hub.post(&c, &b, 1));
    assert_eq!(hub.post(&a, &b, 2), Reply::Ok);
    let msg = ClientMsg::Got {
        letters: vec![(a.id.clone(), letter(2))],
    };
    hub.send(c.conn, msg);
    assert_eq!(hub.held(), 1);
}

#[test]
fn mensagem_nao_passa_de_3_dias() {
    let mut hub = Hub::new();
    let a = hub.login(1);
    let b = hub.login(2);
    hub.friends(&a, &b);
    hub.input(b.conn, Input::Closed);
    let first = hub.now;
    assert_eq!(hub.post(&a, &b, 1), Reply::Ok);
    hub.now += 1_000;
    assert_eq!(hub.post(&a, &b, 2), Reply::Ok);

    assert_eq!(
        purge(&mut hub.store, first + MAIL_TTL_MS),
        Some(first + 1_000 + MAIL_TTL_MS),
        "o despertador apaga a vencida e marca a próxima"
    );
    assert_eq!(hub.held(), 1);

    hub.now = first + 1_000 + MAIL_TTL_MS;
    let since = hub.log.len();
    let b = hub.login(2);
    assert!(hub.mail(&b, since).is_empty());
    assert_eq!(hub.held(), 0);
    assert_eq!(purge(&mut hub.store, hub.now), None);
}

#[test]
fn caixa_cheia_e_mensagem_grande_demais() {
    let mut hub = Hub::new();
    let a = hub.login(1);
    let b = hub.offline(2);
    let b = {
        let back = hub.login(2);
        hub.friends(&a, &back);
        hub.input(back.conn, Input::Closed);
        b
    };
    for n in 0..MAX_MAIL {
        assert_eq!(hub.post(&a, &b, n), Reply::Ok, "{n}");
    }
    error(hub.post(&a, &b, MAX_MAIL));
    hub.now += 60_000;
    hub.input(a.conn, Input::Text(r#"{"seq":0,"msg":{"t":"alive"}}"#));
    for (id, body) in [
        ("curto".to_string(), "x".to_string()),
        (letter(900), String::new()),
        (letter(901), "x".repeat(MAX_MAIL_BODY + 1)),
    ] {
        let msg = ClientMsg::Post {
            to: b.id.clone(),
            id,
            body,
        };
        error(hub.send(a.conn, msg));
    }
    assert_eq!(hub.held(), MAX_MAIL);
}

#[test]
fn mensagens_acumuladas_saem_em_lotes() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    hub.input(b.conn, Input::Closed);
    for n in 0..MAIL_BATCH * 2 + 20 {
        assert_eq!(hub.post(&a, &b, n), Reply::Ok);
    }
    let mut since = hub.log.len();
    let b = hub.login(2);
    let mut sizes = Vec::new();
    loop {
        let letters = hub.mail(&b, since);
        if letters.is_empty() {
            break;
        }
        sizes.push(letters.len());
        since = hub.log.len();
        hub.got(&b, &letters);
    }
    assert_eq!(sizes, [MAIL_BATCH, MAIL_BATCH, 20]);
    assert_eq!(hub.held(), 0);
}

#[test]
fn desfazer_a_amizade_apaga_as_mensagens() {
    let mut hub = Hub::new();
    let (a, b) = (hub.login(1), hub.login(2));
    hub.friends(&a, &b);
    hub.post(&a, &b, 1);
    hub.post(&b, &a, 2);
    let msg = ClientMsg::Remove {
        friend: b.id.clone(),
    };
    assert_eq!(hub.send(a.conn, msg), Reply::Ok);
    assert_eq!(hub.held(), 0);
}

#[test]
fn a_visao_diz_que_ha_chat_e_leva_a_chave_do_klipy() {
    let mut hub = Hub::new();
    let a = hub.login(1);
    assert!(hub.view(&a).chat && hub.view(&a).klipy.is_empty());
    hub.klipy = "abc123".into();
    let b = hub.login(2);
    assert_eq!(hub.view(&b).klipy, "abc123");
}
