//! O jogo aberto daqui com mods, contado aos amigos enquanto estiver rodando.

use crate::state::AppState;
use modlink_core::detect;
use modlink_core::net::Activity;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const EVERY: Duration = Duration::from_secs(5);
/// Quanto esperar o jogo aparecer antes de desistir.
const GIVE_UP: Duration = Duration::from_secs(3 * 60);

pub struct Playing {
    pub activity: Activity,
    pub exe_names: Vec<String>,
    since: Instant,
    seen: bool,
}

impl Playing {
    pub fn new(activity: Activity, exe_names: Vec<String>) -> Playing {
        Playing {
            activity,
            exe_names,
            since: Instant::now(),
            seen: false,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Tick {
    Show,
    Wait,
    Forget,
}

impl Playing {
    /// Conta só o jogo aberto; esquece o que fechou ou nunca abriu.
    fn tick(&mut self, running: bool, waited: Duration) -> Tick {
        self.seen |= running;
        match running {
            true => Tick::Show,
            false if self.seen || waited >= GIVE_UP => Tick::Forget,
            false => Tick::Wait,
        }
    }
}

/// O que contar agora.
fn current(state: &AppState) -> Option<Activity> {
    let mut playing = state.playing.lock().unwrap();
    let game = playing.as_mut()?;
    let running = detect::running(&game.exe_names);
    match game.tick(running, game.since.elapsed()) {
        Tick::Show => Some(game.activity.clone()),
        Tick::Wait => None,
        Tick::Forget => {
            *playing = None;
            None
        }
    }
}

pub fn start(handle: AppHandle) {
    thread::spawn(move || loop {
        thread::sleep(EVERY);
        let state = handle.state::<AppState>();
        let activity = current(&state);
        if let Ok(node) = &state.network {
            node.share_activity(activity.as_ref());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing() -> Playing {
        let activity = Activity {
            game_id: "REPO".into(),
            profile: "Turma".into(),
            mods: 1,
        };
        Playing::new(activity, vec!["REPO.exe".into()])
    }

    #[test]
    fn so_conta_o_jogo_que_esta_aberto() {
        let short = Duration::from_secs(10);
        // Ainda abrindo: não conta, mas espera.
        let mut game = playing();
        assert_eq!(game.tick(false, short), Tick::Wait);
        assert_eq!(game.tick(true, short), Tick::Show);
        // Fechou.
        assert_eq!(game.tick(false, short), Tick::Forget);
        // Nunca abriu.
        assert_eq!(playing().tick(false, GIVE_UP), Tick::Forget);
    }
}
