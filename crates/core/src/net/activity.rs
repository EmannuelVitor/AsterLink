//! O que cada um está jogando com mods, contado de amigo para amigo. Vai
//! cifrado, como o resto: o servidor não lê.

use super::{Node, Status};
use modlink_proto::{Activity, Body};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Repete de vez em quando: quem reabriu o app no meio do caminho fica sabendo.
const REPEAT: Duration = Duration::from_secs(60);

impl Node {
    /// Conta aos amigos online o que este PC está jogando. Chamado de tempos em
    /// tempos: só manda o que mudou.
    pub fn share_activity(&self, playing: Option<&Activity>) {
        if self.status() != Status::Online {
            return;
        }
        // Invisível não conta o que faz.
        let visible = self.inner.visible.load(Ordering::SeqCst);
        let playing = playing.filter(|_| visible).cloned();
        let friends = self.inner.client().view().friends;
        let mut told = self.inner.told.lock().unwrap();
        // Quem saiu ouve de novo quando voltar.
        told.retain(|id, _| friends.iter().any(|f| f.id == *id && f.online));
        for friend in friends.iter().filter(|f| f.online) {
            let news = told.get(&friend.id).is_none_or(|(old, at)| {
                *old != playing || (playing.is_some() && at.elapsed() >= REPEAT)
            });
            if news {
                let body = Body::Activity {
                    playing: playing.clone(),
                };
                self.inner.send_body(&friend.id, &body);
                told.insert(friend.id.clone(), (playing.clone(), Instant::now()));
            }
        }
    }
}
