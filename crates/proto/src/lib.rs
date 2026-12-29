//! O que o app e o servidor precisam combinar: identidade, cifra e mensagens.

mod crypto;
mod msg;

pub use crypto::*;
pub use msg::*;
