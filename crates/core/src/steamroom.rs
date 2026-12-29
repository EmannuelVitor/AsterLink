//! Pergunta ao cliente Steam deste PC em que sala um amigo está.
//!
//! Carrega a biblioteca que a própria Steam instalou: nada da Valve vai junto
//! com o app. É um uso não oficial, então qualquer passo que falhar vira erro e
//! a party continua pelo código da sala.

use anyhow::{bail, ensure, Result};

/// O número da Steam de uma conta é o "account id" somado a isto.
const STEAM_ID_BASE: u64 = 76_561_197_960_265_728;

fn steam_id(account: u32) -> Result<u64> {
    ensure!(account != 0, "abra a Steam e entre na sua conta");
    Ok(STEAM_ID_BASE + u64::from(account))
}

#[cfg(windows)]
pub use windows::{my_steam_id, Rooms};

#[cfg(windows)]
mod windows {
    use super::*;
    use anyhow::Context;
    use libloading::os::windows::{Library, Symbol, LOAD_WITH_ALTERED_SEARCH_PATH};
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    // Posições nas tabelas de métodos de SteamClient020 e SteamFriends017.
    const CREATE_PIPE: usize = 0;
    const RELEASE_PIPE: usize = 1;
    const CONNECT_USER: usize = 2;
    const RELEASE_USER: usize = 4;
    const GET_FRIENDS: usize = 8;
    const FRIEND_GAME: usize = 8;

    type Object = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct GameInfo {
        game: u64,
        ip: u32,
        port: u16,
        query_port: u16,
        lobby: u64,
    }

    /// SAFETY: `object` é uma interface da Steam e `T` é a assinatura do método.
    unsafe fn method<T: Copy>(object: Object, index: usize) -> T {
        let table = *(object as *const *const *const c_void);
        std::mem::transmute_copy(&*table.add(index))
    }

    fn active_process() -> Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Valve\Steam\ActiveProcess")
            .context("não achei a Steam")
    }

    /// Quem está logado na Steam agora.
    pub fn my_steam_id() -> Result<u64> {
        steam_id(active_process()?.get_value("ActiveUser")?)
    }

    /// Fica carregada até o app fechar: a biblioteca tem linhas próprias, e
    /// descarregá-la não é seguro.
    fn library() -> Result<&'static Library> {
        static LIBRARY: OnceLock<Library> = OnceLock::new();
        if let Some(library) = LIBRARY.get() {
            return Ok(library);
        }
        let dll: String = active_process()?.get_value("SteamClientDll64")?;
        // SAFETY: biblioteca do próprio cliente Steam, no caminho que ele registrou.
        let library = unsafe { Library::load_with_flags(dll, LOAD_WITH_ALTERED_SEARCH_PATH)? };
        Ok(LIBRARY.get_or_init(|| library))
    }

    /// Uma ligação com o cliente Steam. Vive numa linha só.
    pub struct Rooms {
        client: Object,
        friends: Object,
        pipe: i32,
        user: i32,
    }

    impl Rooms {
        pub fn open() -> Result<Rooms> {
            // Sem usuário logado a biblioteca não serve para nada.
            my_steam_id()?;
            let library = library()?;
            // SAFETY: assinaturas de ISteamClient conferidas com a Steam instalada.
            unsafe {
                let create: Symbol<unsafe extern "C" fn(*const c_char, *mut i32) -> Object> =
                    library.get(b"CreateInterface\0")?;
                let client = create(c"SteamClient020".as_ptr(), std::ptr::null_mut());
                ensure!(!client.is_null(), "a Steam não entregou SteamClient020");
                let new_pipe: unsafe extern "system" fn(Object) -> i32 =
                    method(client, CREATE_PIPE);
                let pipe = new_pipe(client);
                ensure!(pipe != 0, "a Steam recusou a ligação");
                let connect: unsafe extern "system" fn(Object, i32) -> i32 =
                    method(client, CONNECT_USER);
                let user = connect(client, pipe);
                let mut rooms = Rooms {
                    client,
                    friends: std::ptr::null_mut(),
                    pipe,
                    user,
                };
                if user == 0 {
                    bail!("a Steam recusou o usuário");
                }
                let get_friends: unsafe extern "system" fn(
                    Object,
                    i32,
                    i32,
                    *const c_char,
                ) -> Object = method(client, GET_FRIENDS);
                rooms.friends = get_friends(client, user, pipe, c"SteamFriends017".as_ptr());
                ensure!(!rooms.friends.is_null(), "a Steam não entregou SteamFriends017");
                Ok(rooms)
            }
        }

        /// A sala em que esse amigo da Steam está, no jogo `appid`.
        pub fn room_of(&self, friend: u64, appid: &str) -> Option<u64> {
            let mut info = GameInfo::default();
            // SAFETY: GetFriendGamePlayed preenche a estrutura quando devolve true.
            let playing = unsafe {
                let game: unsafe extern "system" fn(Object, u64, *mut GameInfo) -> bool =
                    method(self.friends, FRIEND_GAME);
                game(self.friends, friend, &mut info)
            };
            let same_game = (info.game & 0x00ff_ffff).to_string() == appid;
            (playing && same_game && info.lobby != 0).then_some(info.lobby)
        }
    }

    impl Drop for Rooms {
        fn drop(&mut self) {
            // SAFETY: fecha o que `open` abriu.
            unsafe {
                if self.user != 0 {
                    let release_user: unsafe extern "system" fn(Object, i32, i32) =
                        method(self.client, RELEASE_USER);
                    release_user(self.client, self.pipe, self.user);
                }
                let release_pipe: unsafe extern "system" fn(Object, i32) -> bool =
                    method(self.client, RELEASE_PIPE);
                release_pipe(self.client, self.pipe);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numero_da_conta_vira_numero_da_steam() {
        assert_eq!(steam_id(1).unwrap(), 76_561_197_960_265_729);
        assert!(steam_id(0).is_err(), "ninguém logado");
    }

    /// Precisa da Steam aberta: `cargo test -p modlink-core steam_de_verdade -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn steam_de_verdade() {
        let rooms = Rooms::open().unwrap();
        // Nós mesmos não somos nosso amigo: responder sem cair já prova a ligação.
        assert_eq!(rooms.room_of(my_steam_id().unwrap(), "0"), None);
        drop(rooms);
        Rooms::open().unwrap();
    }
}
