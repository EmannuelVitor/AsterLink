//! Mensagens entre o app e o servidor. `name`, `wrap` e `body` vão sempre
//! cifrados: o servidor só repassa.

use std::net::SocketAddr;
use serde::{Deserialize, Serialize};

pub const MAX_FRIENDS: usize = 50;
/// Convidados numa party. Cada mudança é contada a todos, e acima disso os
/// avisos estourariam o teto de mensagens por minuto.
pub const MAX_PARTY: usize = 10;
pub const MAX_SHARED: usize = 10;
pub const MAX_PENDING: usize = 50;
/// Modpack cifrado e em base64: 8 MB de conteúdo crescem um terço.
pub const MAX_PACK_TEXT: usize = 11_200_000;
pub const MAX_MESSAGE: usize = 12 * 1024 * 1024;
/// Quadro binário: destino, pedaço de 64 KiB e a sobra da cifra.
pub const MAX_FRAME: usize = 32 + 64 * 1024 + 128;
pub const MAX_PER_MINUTE: u32 = 300;
pub const ALIVE_EVERY_MS: u64 = 30_000;
pub const STALE_AFTER_MS: u64 = 90_000;
/// Uma mensagem de chat espera o amigo no máximo 3 dias no servidor.
pub const MAIL_TTL_MS: u64 = 3 * 24 * 60 * 60 * 1000;
/// Mensagens esperando, de um amigo para outro.
pub const MAX_MAIL: usize = 200;
/// Cifrada e em base64: cabem 2 000 letras ou o endereço de um GIF, com folga.
pub const MAX_MAIL_BODY: usize = 16 * 1024;
/// Quantas o servidor entrega de uma vez; as outras saem depois do `Got`.
pub const MAIL_BATCH: usize = 50;

pub const CLOSE_REPLACED: u16 = 4001;
pub const CLOSE_PROTOCOL: u16 = 4002;
pub const CLOSE_FLOOD: u16 = 4003;
pub const CLOSE_STALE: u16 = 4004;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub seq: u32,
    pub msg: ClientMsg,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello { id: String },
    Auth { proof: String },
    Lookup { code: String },
    Invite { to: String, name: String },
    Answer { from: String, accept: bool, name: String },
    Remove { friend: String },
    Names { names: Vec<(String, String)> },
    Publish { slot: String, generation: u64, pack: String, wraps: Vec<(String, String)> },
    Unpublish { slot: String },
    Fetch { owner: String, slot: String },
    Signal { to: String, body: String },
    Visible { visible: bool },
    Alive,
    /// Mensagem de chat, cifrada. Espera o amigo até `MAIL_TTL_MS`.
    Post { to: String, id: String, body: String },
    /// Já guardei estas aqui, pode apagar: `(de quem, id)`.
    Got { letters: Vec<(String, String)> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Reply { seq: u32, reply: Reply },
    View { view: View },
    Signal { from: String, body: String },
    Mail { letters: Vec<Letter> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Letter {
    pub from: String,
    pub id: String,
    pub body: String,
    /// Há quanto tempo estava esperando.
    pub age_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Reply {
    Challenge { server_key: String, nonce: String },
    Ok,
    Error { message: String },
    Found { id: String },
    Pack { generation: u64, pack: String },
}

/// Tudo o que uma pessoa enxerga. Reenviado inteiro a cada mudança.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub friends: Vec<ViewFriend>,
    pub incoming: Vec<ViewPerson>,
    pub outgoing: Vec<String>,
    pub mine: Vec<ViewMine>,
    /// O servidor sabe guardar mensagens de chat.
    #[serde(default)]
    pub chat: bool,
    /// Chave do Klipy que o dono do servidor configurou. Vazia = sem GIF.
    #[serde(default)]
    pub klipy: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewFriend {
    pub id: String,
    pub name: String,
    pub online: bool,
    pub slots: Vec<ViewSlot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewSlot {
    pub slot: String,
    pub generation: u64,
    pub wrap: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewPerson {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewMine {
    pub slot: String,
    pub generation: u64,
    pub readers: Vec<String>,
}

/// Dentro de `ViewSlot::wrap`: o que só o amigo abre.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wrap {
    pub key: String,
    pub generation: u64,
    pub revision: String,
    pub game_id: String,
    pub profile: String,
    pub mods: usize,
    /// Este amigo foi convidado a pôr e tirar mods.
    #[serde(default)]
    pub community: bool,
    /// Pedidos dele que já foram atendidos.
    #[serde(default)]
    pub applied: Vec<String>,
    /// O dono aceita `.zip` dele: mods de fora da Thunderstore.
    #[serde(default)]
    pub files: bool,
    /// O dono aceita que ele mude opções dos `.cfg` (quem é mais antigo não manda).
    #[serde(default)]
    pub settings: bool,
    /// O dono aceita que ele ligue e desligue mods (idem).
    #[serde(default)]
    pub toggles: bool,
}

/// O que um amigo pede ao outro.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    /// Um mod que só o dono tem, de um modpack compartilhado.
    File { slot: String, full_name: String },
    /// O `.zip` de um pedido do modpack comunitário: o dono pede ao convidado.
    Offered {
        game_id: String,
        slot: String,
        full_name: String,
    },
    /// O perfil do amigo. `have` é o resumo do que já está guardado aqui.
    Card { have: String },
    /// Dados à toa, para medir a ligação.
    Probe { size: u64 },
}

/// O que vai cifrado dentro de `Signal`: o servidor não lê.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Body {
    /// Pedido direto: os dois mandam pacotes com o `token` aos candidatos.
    Offer {
        transfer: u32,
        token: String,
        candidates: Vec<SocketAddr>,
        want: Want,
    },
    Answer {
        transfer: u32,
        candidates: Vec<SocketAddr>,
    },
    /// Pedido pela passagem do servidor, quando o direto falha.
    Relay { transfer: u32, want: Want },
    Refuse { transfer: u32, reason: String },
    /// Mudei o meu perfil; peça de novo.
    Changed {},
    /// Chamada para jogar. O modpack vai pelo compartilhamento `slot`.
    PartyInvite {
        party: String,
        game_id: String,
        profile: String,
        slot: String,
        temporary: bool,
        /// Para o convidado perguntar à Steam dele em que sala o anfitrião está.
        host_steam: u64,
    },
    /// Do convidado para o anfitrião: como ele está.
    PartyStep { party: String, step: Step },
    /// Do anfitrião para os convidados.
    PartyState {
        party: String,
        started: bool,
        code: String,
        members: Vec<PartyMember>,
    },
    PartyEnd { party: String },
    /// Do convidado para o anfitrião: o que o registro dos mods dele mostrou.
    /// Versões antigas não conhecem e deixam passar.
    PartyMods { party: String, report: ModReport },
    /// Os mods do convidado mudaram: o resultado anterior não vale mais.
    /// Versões antigas não conhecem e deixam passar.
    PartyModsCleared { party: String },
    /// O que a pessoa está jogando com mods; vazio quando parou. Versões
    /// antigas não conhecem e deixam passar.
    Activity { playing: Option<Activity> },
}

/// Um jogo aberto com mods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub game_id: String,
    pub profile: String,
    pub mods: usize,
}

/// Nomes dos mods com problema. Nada do texto do registro viaja.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModReport {
    /// Não carregaram, cada um com o motivo.
    pub failed: Vec<String>,
    /// Carregaram e depois escreveram erro.
    pub errored: Vec<String>,
    /// Repetindo erro sem parar durante o jogo, o que costuma derrubar o FPS.
    pub repeating: Vec<String>,
}

/// Como cada um está numa party.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Invited,
    Preparing,
    Ready,
    Playing,
    NoGame,
    Left,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartyMember {
    pub name: String,
    pub step: Step,
}
