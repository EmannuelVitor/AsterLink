//! Dois PCs simulados, ligados pelo servidor de teste (as mesmas regras do
//! Worker) rodando em 127.0.0.1.

use anyhow::{bail, Result};
use modlink_core::card::Card;
use modlink_core::catalog::Catalog;
use modlink_core::community::{self, Setting, Toggle};
use modlink_core::config;
use modlink_core::chat::{Content, Gif, Suggestion};
use modlink_core::http::Fetch;
use modlink_core::manager::{self, InstallEnv};
use modlink_core::modlog::ModReport;
use modlink_core::net::{Activity, Config, Node, PackInfo, Status, MAX_FRIENDS};
use modlink_core::pack;
use modlink_core::party::{Invite, Step};
use modlink_core::profile::Profile;
use modlink_core::store::{Index, Want};
use modlink_core::sync::{Follow, Report};
use modlink_hub::native::TestServer;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CATALOG: &str = r#"{"games":{"repo":{"r2modman":[{
  "meta":{"displayName":"R.E.P.O."},"settingsIdentifier":"REPO",
  "packageIndex":"https://test/index","packageLoader":"bepinex",
  "installRules":[
    {"route":"BepInEx/plugins","defaultFileExtensions":[".dll"],"trackingMethod":"subdir","subRoutes":[],"isDefaultLocation":true},
    {"route":"BepInEx/config","defaultFileExtensions":[],"trackingMethod":"none","subRoutes":[]}
  ]}]}},"modloaderPackages":[]}"#;

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// O zip de um mod "da Thunderstore": o conteúdo diz a versão.
fn store_zip(name: &str, version: &str) -> Vec<u8> {
    zip_of(&[("plugins/mod.dll", &format!("{name} {version}"))])
}

/// Thunderstore de mentira, contando quantos arquivos foram baixados dela.
#[derive(Default)]
struct Store {
    downloads: AtomicUsize,
    offline: AtomicBool,
}

impl Fetch for Store {
    fn get(&self, url: &str) -> Result<Vec<u8>> {
        if self.offline.load(Ordering::SeqCst) {
            bail!("sem internet");
        }
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let mut parts = url.rsplit('/');
        let (version, name) = (parts.next().unwrap(), parts.next().unwrap());
        Ok(store_zip(name, version))
    }
}

fn index() -> Arc<Index> {
    let packages: Vec<_> = ["A-Um", "B-Dois", "C-Tres"]
        .iter()
        .map(|full| {
            let (owner, name) = full.split_once('-').unwrap();
            let versions: Vec<_> = ["2.0.0", "1.0.0"]
                .iter()
                .map(|v| {
                    serde_json::json!({
                        "version_number": v,
                        "download_url": format!("https://test/{full}/{v}"),
                        "file_size": store_zip(full, v).len(),
                    })
                })
                .collect();
            serde_json::json!({"full_name": full, "name": name, "owner": owner, "versions": versions})
        })
        .collect();
    let mut index = Index::default();
    index
        .add_chunk(&serde_json::to_string(&packages).unwrap())
        .unwrap();
    Arc::new(index)
}

struct Pc {
    node: Node,
    data: PathBuf,
    catalog: Catalog,
    store: Store,
}

fn config(data: &Path, name: &str, server: &str) -> Config {
    Config {
        data: data.to_path_buf(),
        name: name.into(),
        server: server.into(),
        stun: Vec::new(),
        direct: false,
    }
}

impl Pc {
    /// Liga o PC e espera o servidor aceitá-lo.
    fn new(root: &Path, name: &str, server: &TestServer) -> Pc {
        let data = root.join(name);
        Pc::start(config(&data, name, &server.url()))
    }

    /// Manda arquivos direto, com um STUN de mentira neste PC.
    fn direct(root: &Path, name: &str, server: &TestServer) -> Pc {
        let data = root.join(name);
        Pc::start(Config {
            stun: vec![fake_stun()],
            direct: true,
            ..config(&data, name, &server.url())
        })
    }

    fn start(config: Config) -> Pc {
        let data = config.data.clone();
        let node = Node::start(config, || {}).unwrap();
        wait_until("conectar", || node.status() == Status::Online);
        Pc {
            node,
            data,
            catalog: Catalog::parse(CATALOG).unwrap(),
            store: Store::default(),
        }
    }

    fn env(&self) -> InstallEnv<'_> {
        InstallEnv {
            catalog: &self.catalog,
            game: self.catalog.game("REPO").unwrap(),
            fetch: &self.store,
            cache: self.data.join("cache"),
        }
    }

    fn open(&self, profile: &str) -> Profile {
        Profile::open(&self.data, "REPO", profile).unwrap()
    }

    fn install(&self, profile: &str, name: &str, version: &str) {
        let want = [Want {
            full_name: name.into(),
            version: Some(version.into()),
        }];
        manager::install(&self.env(), &index(), &mut self.open(profile), &want, &|_, _, _| {})
            .unwrap();
    }

    /// Liga o compartilhamento (se preciso) e manda a versão atual ao servidor.
    fn publish(&self, profile: &str) {
        self.node.set_shared("REPO", profile, true).unwrap();
        assert_eq!(self.node.publish_changed(&|_| false), []);
    }

    /// Segue o primeiro modpack que o dono publicou.
    fn follow(&self, owner: &Pc, trust: bool) -> String {
        wait_until("o modpack aparecer", || !self.packs(owner).is_empty());
        let pack = self.packs(owner).remove(0);
        self.node
            .follow(owner.node.id(), &pack.slot, trust, trust)
            .unwrap()
    }

    fn packs(&self, owner: &Pc) -> Vec<PackInfo> {
        self.node.remote_packs(owner.node.id()).unwrap_or_default()
    }

    /// Como a sincronização automática faz.
    fn sync(&self, profile: &str) -> Result<Option<Report>> {
        self.node
            .sync(&self.env(), profile, false, &|_| Some(index()), &|_, _, _| {})
    }

    /// Como o botão "Sincronizar agora" faz.
    fn sync_asked(&self, profile: &str) -> Result<Option<Report>> {
        self.node
            .sync(&self.env(), profile, true, &|_| Some(index()), &|_, _, _| {})
    }

    /// Espera a mudança do dono chegar e aplica.
    fn pull(&self, profile: &str) -> Report {
        let current = Follow::load(&self.open(profile)).unwrap().revision;
        wait_until("a versão nova chegar", || {
            let follow = Follow::load(&self.open(profile)).unwrap();
            self.node
                .remote_packs(&follow.owner)
                .is_ok_and(|p| p.iter().any(|p| p.slot == follow.slot && p.revision != current))
        });
        self.sync(profile).unwrap().unwrap()
    }

    fn dll(&self, profile: &str, name: &str) -> Option<String> {
        fs::read_to_string(
            self.open(profile)
                .dir
                .join(format!("BepInEx/plugins/{name}/mod.dll")),
        )
        .ok()
    }

    fn code(&self) -> String {
        self.node.my_code()
    }
}

fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `a` pede, `b` aceita.
fn friends(a: &Pc, b: &Pc) {
    let asked = a.node.add_code(&b.code()).unwrap();
    wait_until("o pedido chegar", || {
        b.node.requests().iter().any(|r| r.id == a.node.id())
    });
    let request = b.node.requests().remove(0);
    assert_eq!(asked.code, request.code, "os dois veem o mesmo código");
    b.node.answer(&request.id, true).unwrap();
    wait_until("virarem amigos", || {
        a.node.friends().iter().any(|f| f.id == b.node.id())
    });
}

fn online(of: &Pc, friend: &Pc) -> bool {
    of.node
        .friends()
        .iter()
        .any(|f| f.id == friend.node.id() && f.online)
}

#[test]
fn pedido_chega_mesmo_com_o_outro_offline() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let beto = Pc::new(tmp.path(), "beto", &server);
    let code = beto.code();
    drop(beto);
    let ana = Pc::new(tmp.path(), "ana", &server);
    ana.node.add_code(&code).unwrap();
    assert_eq!(ana.node.outgoing().len(), 1);

    let beto = Pc::new(tmp.path(), "beto", &server);
    wait_until("o pedido chegar", || !beto.node.requests().is_empty());
    assert_eq!(beto.node.requests()[0].name, "ana");
}

#[test]
fn aceite_deixa_os_dois_amigos_com_nome_e_codigo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    assert!(ana.node.add_code(&ana.code()).is_err(), "o próprio código");
    assert!(ana.node.add_code("isso não é um código").is_err());
    assert!(ana.node.add_code("0000-0000-0000").is_err());
    friends(&ana, &beto);
    wait_until("os dois online", || {
        online(&ana, &beto) && online(&beto, &ana)
    });
    let (a, b) = (ana.node.friends().remove(0), beto.node.friends().remove(0));
    assert_eq!((a.name.as_str(), b.name.as_str()), ("beto", "ana"));
    assert_eq!(a.code, b.code);
    assert!(ana.node.outgoing().is_empty() && beto.node.requests().is_empty());

    beto.node.set_name("Beto Novo");
    wait_until("o nome novo chegar", || {
        ana.node.friends()[0].name == "Beto Novo"
    });
    beto.node.unfriend(ana.node.id()).unwrap();
    wait_until("sumir da lista", || ana.node.friends().is_empty());
}

#[test]
fn codigo_trocado_pelo_servidor_e_recusado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (ana, beto, intruso) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
        Pc::new(tmp.path(), "intruso", &server),
    );
    server.put(&format!("code:{}", beto.code()), intruso.node.id());
    let error = ana.node.add_code(&beto.code()).unwrap_err();
    assert!(error.to_string().contains("pessoa errada"), "{error}");
    assert!(intruso.node.requests().is_empty());
}

#[test]
fn presenca_acompanha_abrir_fechar_e_invisivel() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    wait_until("online", || online(&ana, &beto));
    beto.node.set_visible(false);
    wait_until("invisível", || !online(&ana, &beto));
    beto.node.set_visible(true);
    wait_until("visível de novo", || online(&ana, &beto));
    drop(beto);
    wait_until("fechou o app", || !ana.node.friends()[0].online);
}

#[test]
fn reconecta_depois_de_cair() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    server.drop_connections();
    wait_until("perceber a queda", || ana.node.status() != Status::Online);
    // Sem servidor, o amigo continua na lista.
    assert_eq!(ana.node.friends()[0].name, "beto");
    assert!(!ana.node.friends()[0].online);
    wait_until("voltar", || online(&ana, &beto) && online(&beto, &ana));
}

#[test]
fn copia_da_identidade_nao_fica_brigando() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let ana = Pc::new(tmp.path(), "ana", &server);
    let copy = tmp.path().join("copia");
    fs::create_dir_all(&copy).unwrap();
    fs::copy(ana.data.join("identity.key"), copy.join("identity.key")).unwrap();
    let other = Pc::new(tmp.path(), "copia", &server);
    wait_until("o antigo parar", || ana.node.status() == Status::Replaced);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(ana.node.status(), Status::Replaced);
    assert_eq!(other.node.status(), Status::Online);
}

#[test]
fn sem_servidor_nao_quebra() {
    let tmp = tempfile::tempdir().unwrap();
    let node = Node::start(config(tmp.path(), "a", ""), || {}).unwrap();
    assert_eq!(node.status(), Status::Unset);
    assert!(node.friends().is_empty());
    assert_eq!(node.my_code().len(), 14);
    let error = node.add_code("0000-0000-0000").unwrap_err();
    assert!(error.to_string().contains("sem conexão"), "{error}");

    node.set_server("http://127.0.0.1:1").unwrap();
    wait_until("falhar", || matches!(node.status(), Status::Failed(_)));
    // Fora deste PC, só com https.
    assert!(node.set_server("http://exemplo.com").is_err());
    assert!(node.set_server("ftp://x").is_err());
    node.set_server("").unwrap();
    wait_until("desligar", || node.status() == Status::Unset);
}

#[test]
fn amigo_alem_do_limite_e_recusado() {
    assert_eq!(MAX_FRIENDS, 50);
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let host = Pc::new(tmp.path(), "host", &server);
    let others: Vec<Pc> = (0..=MAX_FRIENDS)
        .map(|i| Pc::new(tmp.path(), &format!("pc{i}"), &server))
        .collect();
    for (i, other) in others.iter().enumerate().take(MAX_FRIENDS) {
        friends(other, &host);
        assert_eq!(host.node.friends().len(), i + 1);
    }
    let extra = &others[MAX_FRIENDS];
    extra.node.add_code(&host.code()).unwrap();
    wait_until("o pedido chegar", || !host.node.requests().is_empty());
    assert!(host.node.answer(extra.node.id(), true).is_err());
    assert_eq!(host.node.friends().len(), MAX_FRIENDS);
}

/// Dois amigos, o dono já com um perfil "Turma" de um mod.
fn owner_and_friend(server: &TestServer, root: &Path) -> (Pc, Pc) {
    let (dono, amigo) = (Pc::new(root, "dono", server), Pc::new(root, "amigo", server));
    friends(&amigo, &dono);
    Profile::create(&dono.data, "REPO", "Turma").unwrap();
    dono.install("Turma", "A-Um", "1.0.0");
    (dono, amigo)
}

fn local_mod(pc: &Pc) {
    let zip = zip_of(&[
        ("manifest.json", r#"{"name":"Caseiro","version_number":"1.0.0"}"#),
        ("mod.dll", "feito em casa"),
    ]);
    manager::install_local(&pc.env(), &mut pc.open("Turma"), &zip).unwrap();
}

#[test]
fn renomear_nao_solta_quem_segue() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();
    let slot = amigo.packs(&dono)[0].slot.clone();

    Profile::rename(&dono.data, "REPO", "Turma", "Sexta").unwrap();
    dono.node.rename_shared("REPO", "Turma", "Sexta").unwrap();
    assert!(dono.node.is_shared("REPO", "Sexta"));
    assert!(!dono.node.is_shared("REPO", "Turma"));
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("o nome novo chegar", || {
        amigo.packs(&dono).iter().any(|p| p.profile == "Sexta")
    });
    let packs = amigo.packs(&dono);
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].slot, slot, "o mesmo compartilhamento");
}

#[test]
fn amigo_ve_o_que_o_outro_esta_jogando() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let playing = Activity {
        game_id: "REPO".into(),
        profile: "Turma".into(),
        mods: 1,
    };
    let seen = || {
        let friends = amigo.node.friends().into_iter();
        friends.filter(|f| f.id == dono.node.id()).find_map(|f| f.playing)
    };
    wait_until("o amigo ver o jogo", || {
        dono.node.share_activity(Some(&playing));
        seen() == Some(playing.clone())
    });
    wait_until("o amigo ver que parou", || {
        dono.node.share_activity(None);
        seen().is_none()
    });
    wait_until("o jogo de novo", || {
        dono.node.share_activity(Some(&playing));
        seen().is_some()
    });
    // Invisível não conta o que faz.
    dono.node.set_visible(false);
    wait_until("sumir", || {
        dono.node.share_activity(Some(&playing));
        seen().is_none()
    });
}

#[test]
fn segue_com_o_dono_offline() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    let id = dono.node.id().to_string();
    drop(dono);
    wait_until("o dono sair", || !amigo.node.friends()[0].online);

    let pack = amigo.node.remote_packs(&id).unwrap().remove(0);
    assert_eq!((pack.profile.as_str(), pack.mods), ("Turma", 1));
    let name = amigo.node.follow(&id, &pack.slot, false, false).unwrap();
    assert_eq!(name, "Turma (de dono)");
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.added, ["A-Um"]);
    assert_eq!(report.from_store, 1);
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0");
}

#[test]
fn espelha_cada_mudanca() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.install("Turma", "B-Dois", "2.0.0");
    let config = dono.open("Turma").dir.join("BepInEx/config/jogo.cfg");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "vida = 100").unwrap();
    dono.publish("Turma");

    let name = amigo.follow(&dono, false);
    let first = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(first.added.len(), 2);
    assert!(amigo.sync(&name).unwrap().is_none(), "sem mudanças, não faz nada");

    // Dono sobe uma versão, desce outra, desliga, adiciona e muda a config.
    dono.install("Turma", "A-Um", "2.0.0");
    dono.install("Turma", "B-Dois", "1.0.0");
    dono.install("Turma", "C-Tres", "1.0.0");
    manager::set_enabled(&mut dono.open("Turma"), "C-Tres", false).unwrap();
    fs::write(&config, "vida = 500").unwrap();
    dono.publish("Turma");

    let second = amigo.pull(&name);
    assert_eq!(second.added, ["C-Tres"]);
    assert_eq!(second.changed, ["A-Um", "B-Dois"]);
    assert_eq!(second.configs, 1);
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 2.0.0");
    assert_eq!(amigo.dll(&name, "B-Dois").unwrap(), "B-Dois 1.0.0");
    assert!(amigo.dll(&name, "C-Tres").is_none(), "desligado como no dono");
    let copy = amigo.open(&name).dir.join("BepInEx/config/jogo.cfg");
    assert_eq!(fs::read_to_string(&copy).unwrap(), "vida = 500");

    manager::uninstall(&mut dono.open("Turma"), "B-Dois").unwrap();
    dono.publish("Turma");
    assert_eq!(amigo.pull(&name).removed, ["B-Dois"]);
}

#[test]
fn sincronizacao_desligada_so_muda_quando_pede() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();
    Follow::set_paused(&amigo.open(&name), true).unwrap();

    let before = amigo.packs(&dono).remove(0).revision;
    dono.install("Turma", "A-Um", "2.0.0");
    dono.publish("Turma");
    wait_until("a versão nova chegar", || {
        amigo.packs(&dono).iter().any(|p| p.revision != before)
    });

    assert!(amigo.sync(&name).unwrap().is_none(), "desligada, não mexe sozinha");
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0");

    let report = amigo.sync_asked(&name).unwrap().unwrap();
    assert_eq!(report.changed, ["A-Um"]);
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 2.0.0");
    let follow = Follow::load(&amigo.open(&name)).unwrap();
    assert!(follow.paused, "pedir uma vez não religa a automática");
}

#[test]
fn mod_local_fica_pendente_ou_e_ignorado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    local_mod(&dono);
    dono.publish("Turma");

    dono.node.set_visible(false);
    wait_until("parecer offline", || !amigo.node.friends()[0].online);

    let name = amigo.follow(&dono, true);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.pending, ["Local-Caseiro"]);
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0", "o resto entra");
    assert!(
        amigo.sync(&name).unwrap().is_none(),
        "com o dono fora, não baixa o modpack de novo à toa"
    );
    dono.node.set_visible(true);
    wait_until("o dono voltar", || amigo.node.friends()[0].online);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert!(report.pending.is_empty(), "{report:?}");

    let name = amigo.follow(&dono, false);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.skipped, ["Local-Caseiro"]);
    assert!(report.pending.is_empty());
    assert!(amigo.sync(&name).unwrap().is_none());
}

#[test]
fn amigo_novo_le_depois_que_o_dono_abre() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dono = Pc::new(tmp.path(), "dono", &server);
    Profile::create(&dono.data, "REPO", "Turma").unwrap();
    dono.publish("Turma");
    let amigo = Pc::new(tmp.path(), "amigo", &server);
    friends(&amigo, &dono);
    assert!(amigo.packs(&dono).is_empty(), "ainda sem a chave");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("o modpack aparecer", || amigo.packs(&dono).len() == 1);
}

#[test]
fn versao_antiga_reenviada_e_recusada() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();

    let profile = amigo.open(&name);
    let mut follow = Follow::load(&profile).unwrap();
    follow.generation += 10;
    follow.save(&profile).unwrap();
    let error = amigo.sync(&name).unwrap_err();
    assert!(error.to_string().contains("antiga"), "{error}");
}

#[test]
fn amigo_removido_perde_o_acesso_e_mantem_o_perfil() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();

    dono.node.unfriend(amigo.node.id()).unwrap();
    wait_until("perder o amigo", || amigo.node.friends().is_empty());
    let error = amigo.sync(&name).unwrap_err();
    assert!(error.to_string().contains("amigos"), "{error}");
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0");
}

#[test]
fn parou_de_compartilhar() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();
    assert!(dono.node.is_shared("REPO", "Turma"));

    dono.node.set_shared("REPO", "Turma", false).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("sumir", || amigo.packs(&dono).is_empty());
    let error = amigo.sync(&name).unwrap_err();
    assert!(error.to_string().contains("parou de compartilhar"), "{error}");
}

#[test]
fn grande_demais_avisa_e_nao_publica() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let mut profile = dono.open("Turma");
    let mut big = profile.mods[0].clone();
    big.description = "x".repeat(9 * 1024 * 1024);
    profile.mods = vec![big];
    profile.save().unwrap();
    dono.node.set_shared("REPO", "Turma", true).unwrap();
    let errors = dono.node.publish_changed(&|_| false);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].1.contains("grande demais"), "{errors:?}");
    assert!(amigo.packs(&dono).is_empty());
}

/// Sem cópia tirada com o jogo fechado, não há o que mandar: avisa.
#[test]
fn com_o_jogo_aberto_e_sem_versao_estavel_avisa() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.node.set_shared("REPO", "Turma", true).unwrap();
    let errors = dono.node.publish_changed(&|game| game == "REPO");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].1.contains("fechar o jogo"), "{errors:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert!(amigo.packs(&dono).is_empty());
    dono.publish("Turma");
    wait_until("o modpack aparecer", || amigo.packs(&dono).len() == 1);
}

#[test]
fn falha_na_loja_tenta_de_novo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.store.offline.store(true, Ordering::SeqCst);
    assert!(amigo.sync(&name).is_err());
    amigo.store.offline.store(false, Ordering::SeqCst);
    assert_eq!(amigo.sync(&name).unwrap().unwrap().from_store, 1);
}

fn card(phrase: &str) -> Card {
    Card {
        app: String::new(),
        cover: 2,
        frame: 1,
        color: 2,
        phrase: phrase.into(),
        game: "R.E.P.O.".into(),
        photo: "/9j/4AAQSkZJRg==".into(),
    }
}

fn card_of(pc: &Pc, friend: &Pc) -> Card {
    pc.node.friend_card(friend.node.id())
}

/// Como o app faz de tempos em tempos.
fn wait_card(pc: &Pc, friend: &Pc, expected: &Card) {
    // No caminho o perfil ganha a versão do app de quem mandou.
    let expected = Card {
        app: env!("CARGO_PKG_VERSION").into(),
        ..expected.clone()
    };
    wait_until("o perfil chegar", || {
        pc.node.fetch_cards();
        card_of(pc, friend) == expected
    });
}

#[test]
fn perfil_vai_direto_e_fica_guardado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dono = Pc::direct(tmp.path(), "dono", &server);
    let amigo = Pc::direct(tmp.path(), "amigo", &server);
    friends(&amigo, &dono);
    dono.node.set_card(card("primeira")).unwrap();
    assert_eq!(dono.node.my_card(), card("primeira"));
    wait_card(&amigo, &dono, &card("primeira"));

    // Mudou: o aviso faz o amigo pedir de novo, sem esperar.
    dono.node.set_card(card("segunda")).unwrap();
    wait_card(&amigo, &dono, &card("segunda"));

    // Com o dono fora, o perfil guardado continua.
    let id = dono.node.id().to_string();
    drop(dono);
    wait_until("o dono sair", || !amigo.node.friends()[0].online);
    amigo.node.fetch_cards();
    assert_eq!(amigo.node.friend_card(&id).phrase, "segunda");
}

#[test]
fn perfil_nunca_passa_pelo_servidor() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.node.set_card(card("só direto")).unwrap();
    for _ in 0..3 {
        amigo.node.fetch_cards();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(card_of(&amigo, &dono), Card::default());
}

#[test]
fn desfazer_a_amizade_apaga_o_perfil_guardado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dono = Pc::direct(tmp.path(), "dono", &server);
    let amigo = Pc::direct(tmp.path(), "amigo", &server);
    friends(&amigo, &dono);
    dono.node.set_card(card("tchau")).unwrap();
    wait_card(&amigo, &dono, &card("tchau"));
    dono.node.unfriend(amigo.node.id()).unwrap();
    wait_until("apagar", || card_of(&amigo, &dono) == Card::default());
}

/// Responde como um servidor STUN: diz a cada um o endereço de onde perguntou.
fn fake_stun() -> String {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut buffer = [0; 100];
        while let Ok((length, from)) = socket.recv_from(&mut buffer) {
            let std::net::IpAddr::V4(ip) = from.ip() else {
                continue;
            };
            if length < 20 {
                continue;
            }
            let cookie = [0x21, 0x12, 0xa4, 0x42];
            let mut reply = vec![1, 1, 0, 12];
            reply.extend(&buffer[4..20]);
            reply.extend([0, 0x20, 0, 8, 0, 1]);
            reply.extend((from.port() ^ 0x2112).to_be_bytes());
            reply.extend(ip.octets().iter().zip(cookie).map(|(a, b)| a ^ b));
            let _ = socket.send_to(&reply, from);
        }
    });
    address
}

/// Como `owner_and_friend`, com o atalho direto ligado e um mod caseiro.
fn direct_owner_and_friend(server: &TestServer, root: &Path) -> (Pc, Pc) {
    let dono = Pc::direct(root, "dono", server);
    let amigo = Pc::direct(root, "amigo", server);
    friends(&amigo, &dono);
    Profile::create(&dono.data, "REPO", "Turma").unwrap();
    local_mod(&dono);
    dono.publish("Turma");
    (dono, amigo)
}

#[test]
fn arquivo_vai_direto() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = direct_owner_and_friend(&server, tmp.path());
    let name = amigo.follow(&dono, true);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.from_friend, 1);
    assert_eq!(amigo.dll(&name, "Local-Caseiro").unwrap(), "feito em casa");

    let probe = amigo.node.probe(dono.node.id(), 3_000_000).unwrap();
    assert_eq!((probe.via, probe.bytes), ("direct", 3_000_000));
}

#[test]
fn nao_amigo_nao_recebe() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dono = Pc::direct(tmp.path(), "dono", &server);
    let estranho = Pc::direct(tmp.path(), "estranho", &server);
    let started = Instant::now();
    assert!(estranho.node.probe(dono.node.id(), 1000).is_err());
    assert!(started.elapsed() < Duration::from_secs(2), "recusa na hora");
}

#[test]
fn invisivel_nao_entrega() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = direct_owner_and_friend(&server, tmp.path());
    let name = amigo.follow(&dono, true);
    dono.node.set_visible(false);
    wait_until("parecer offline", || !amigo.node.friends()[0].online);
    assert!(amigo.node.probe(dono.node.id(), 1000).is_err());
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.pending, ["Local-Caseiro"]);
}

#[test]
fn deixou_de_compartilhar_nao_entrega() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = direct_owner_and_friend(&server, tmp.path());
    let name = amigo.follow(&dono, true);
    // O dono desligou, mas o servidor ainda não apagou a versão publicada.
    dono.node.set_shared("REPO", "Turma", false).unwrap();
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.pending, ["Local-Caseiro"]);
}

/// Um mod caseiro de `size` bytes que não encolhem, para encher a passagem.
fn big_mod(pc: &Pc, size: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let body: Vec<u8> = (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer.start_file("manifest.json", stored).unwrap();
    writer
        .write_all(br#"{"name":"Caseiro","version_number":"1.0.0"}"#)
        .unwrap();
    writer.start_file("mod.dll", stored).unwrap();
    writer.write_all(&body).unwrap();
    let zip = writer.finish().unwrap().into_inner();
    manager::install_local(&pc.env(), &mut pc.open("Turma"), &zip).unwrap();
    body
}

fn installed_dll(pc: &Pc, profile: &str) -> Vec<u8> {
    fs::read(
        pc.open(profile)
            .dir
            .join("BepInEx/plugins/Local-Caseiro/mod.dll"),
    )
    .unwrap()
}

#[test]
fn mod_local_passa_pelo_servidor() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let body = big_mod(&dono, 30_000_000);
    dono.publish("Turma");
    let name = amigo.follow(&dono, true);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.from_friend, 1);
    assert!(installed_dll(&amigo, &name) == body, "conteúdo idêntico");
}

#[test]
fn dono_offline_aplica_o_resto_e_completa_depois() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    local_mod(&dono);
    dono.publish("Turma");
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    let data = dono.data.clone();
    drop(dono);
    wait_until("o dono sair", || !amigo.node.friends()[0].online);

    let id = amigo.node.friends()[0].id.clone();
    let slot = amigo.node.remote_packs(&id).unwrap()[0].slot.clone();
    let name = amigo.node.follow(&id, &slot, true, true).unwrap();
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.added, ["A-Um"]);
    assert_eq!(report.pending, ["Local-Caseiro"]);

    let _dono = Pc::start(config(&data, "dono", &server.url()));
    wait_until("o dono voltar", || amigo.node.friends()[0].online);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.added, ["Local-Caseiro"]);
    assert!(amigo.sync(&name).unwrap().is_none());
}

#[test]
fn remocao_no_meio_para_a_transferencia() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    big_mod(&dono, 30_000_000);
    dono.publish("Turma");
    let name = amigo.follow(&dono, true);
    let started = Instant::now();
    let report = std::thread::scope(|scope| {
        let sync = scope.spawn(|| amigo.sync(&name));
        // O mod caseiro é o segundo: dá tempo de a passagem começar.
        std::thread::sleep(Duration::from_millis(300));
        dono.node.unfriend(amigo.node.id()).unwrap();
        sync.join().unwrap()
    });
    assert!(started.elapsed() < Duration::from_secs(10), "para logo");
    let report = report.unwrap().unwrap();
    assert_eq!(report.pending, ["Local-Caseiro"]);
}

#[test]
fn acima_de_200mb_e_recusado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    local_mod(&dono);
    let original = dono.open("Turma").dir.join("_local/Local-Caseiro.zip");
    fs::OpenOptions::new()
        .write(true)
        .open(&original)
        .unwrap()
        .set_len(200 * 1024 * 1024 + 1)
        .unwrap();
    dono.publish("Turma");
    let name = amigo.follow(&dono, true);
    let started = Instant::now();
    let report = amigo.sync(&name).unwrap().unwrap();
    assert_eq!(report.pending, ["Local-Caseiro"]);
    assert!(started.elapsed() < Duration::from_secs(20), "recusa sem mandar");
}

#[test]
fn testar_informa_o_caminho() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let probe = amigo.node.probe(dono.node.id(), 8_000_000).unwrap();
    assert_eq!((probe.via, probe.bytes), ("server", 2_000_000));
}

#[test]
fn invisivel_ainda_recebe() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = direct_owner_and_friend(&server, tmp.path());
    amigo.node.set_visible(false);
    wait_until("parecer offline", || !dono.node.friends()[0].online);
    let name = amigo.follow(&dono, true);
    let report = amigo.sync(&name).unwrap().unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(amigo.node.probe(dono.node.id(), 1000).unwrap().via, "direct");
}

#[test]
fn arquivo_de_amigos_da_versao_antiga_continua_valendo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("dono");
    fs::create_dir_all(&data).unwrap();
    fs::write(
        data.join("friends.json"),
        r#"{"friends":[{"id":"ab","name":"Antigo","address":"10.0.0.2:47800"}],
            "shared":[{"game_id":"REPO","profile":"Turma"}]}"#,
    )
    .unwrap();
    let dono = Pc::start(config(&data, "dono", &server.url()));
    Profile::create(&dono.data, "REPO", "Turma").unwrap();
    assert!(dono.node.is_shared("REPO", "Turma"));
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    let amigo = Pc::new(tmp.path(), "amigo", &server);
    friends(&amigo, &dono);
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("o modpack aparecer", || amigo.packs(&dono).len() == 1);
}

/// O anfitrião cria a party, publica o perfil e chama o amigo.
fn chamar(dono: &Pc, amigo: &Pc) -> Invite {
    dono.node.start_party("REPO", "Turma", 42).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    dono.node.invite_to_party(amigo.node.id()).unwrap();
    wait_until("o convite chegar", || !amigo.node.party_invites().is_empty());
    amigo.node.party_invites().remove(0)
}

fn step_seen_by(host: &Pc) -> Option<Step> {
    host.node.party()?.members.first().map(|m| m.step)
}

#[test]
fn o_anfitriao_fica_sabendo_do_mod_que_falhou_no_amigo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let invite = chamar(&dono, &amigo);
    amigo.node.accept_party(&invite.party).unwrap();
    wait_until("o anfitrião ver quem aceitou", || step_seen_by(&dono) == Some(Step::Preparing));
    let seen = || dono.node.party().unwrap().members[0].mods.clone();
    assert_eq!(seen(), None, "ainda não conferiu");

    let report = ModReport {
        failed: vec!["Quebrado 1.0 (erro ao carregar)".into()],
        errored: vec!["x\u{7}".repeat(300)],
        repeating: vec!["Sconeys-Gnomes".into()],
    };
    amigo.node.set_party_mods(report.clone());
    wait_until("o anfitrião saber dos mods", || seen().is_some());
    let got = seen().unwrap();
    assert_eq!(got.failed, report.failed);
    assert_eq!(got.errored, ["x".repeat(80)], "texto de fora chega limpo e curto");
    assert_eq!(got.repeating, report.repeating);
    assert_eq!(amigo.node.party().unwrap().mods, Some(got), "o amigo vê o que mandou");

    dono.node.set_party_mods(ModReport::default());
    assert_eq!(dono.node.party().unwrap().mods, Some(ModReport::default()));

    // Os mods mudaram: o resultado antigo sai dos dois lados.
    amigo.node.clear_party_mods();
    assert_eq!(amigo.node.party().unwrap().mods, None);
    wait_until("o aviso sair no anfitrião", || seen().is_none());
    dono.node.clear_party_mods();
    assert_eq!(dono.node.party().unwrap().mods, None);
}

#[test]
fn party_convite_aceito_aparece_para_os_dois() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());

    let invite = chamar(&dono, &amigo);
    assert_eq!((invite.game_id.as_str(), invite.profile.as_str()), ("REPO", "Turma"));
    assert_eq!((invite.host.as_str(), invite.host_name.as_str()), (dono.node.id(), "dono"));
    assert_eq!((invite.host_steam, invite.temporary), (42, true));
    assert_eq!(step_seen_by(&dono), Some(Step::Invited));

    let party = amigo.node.accept_party(&invite.party).unwrap();
    assert!(!party.hosting);
    assert_eq!(party.step, Step::Preparing);
    assert!(amigo.node.party_invites().is_empty());
    wait_until("o anfitrião ver quem aceitou", || step_seen_by(&dono) == Some(Step::Preparing));

    // O modpack vem pelo compartilhamento do convite.
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    let name = amigo.node.follow(&invite.host, &invite.slot, false, false).unwrap();
    amigo.sync(&name).unwrap().unwrap();
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0");

    amigo.node.set_party_step(Step::Ready);
    wait_until("o anfitrião ver pronto", || step_seen_by(&dono) == Some(Step::Ready));
    dono.node.set_party_started(true);
    wait_until("o amigo saber que começou", || amigo.node.party().unwrap().started);
    // A cada Jogar do anfitrião a conferência recomeça e os convidados voltam a esperar.
    dono.node.set_party_started(false);
    wait_until("o amigo voltar a esperar", || !amigo.node.party().unwrap().started);
    dono.node.set_party_started(true);
    dono.node.set_party_code("ABC123");
    wait_until("o código chegar", || amigo.node.party().unwrap().code == "ABC123");
    let seen = amigo.node.party().unwrap();
    assert_eq!(seen.members[0].name, "amigo");
    assert_eq!(seen.members[0].id, "", "convidado não recebe identidades");
}

/// O passo do convidado e o Jogar do anfitrião saem de linhas diferentes: o
/// estado antigo não pode chegar depois do novo.
#[test]
fn party_o_estado_antigo_nao_passa_na_frente_do_novo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let invite = chamar(&dono, &amigo);
    amigo.node.accept_party(&invite.party).unwrap();
    wait_until("o anfitrião ver quem aceitou", || step_seen_by(&dono) == Some(Step::Preparing));

    // Menos de 300 mensagens por minuto, o limite do servidor.
    for round in 0..60 {
        let step = if round % 2 == 0 { Step::Ready } else { Step::Preparing };
        let started = round % 2 == 0;
        amigo.node.set_party_step(step);
        // Sem pausa: o Jogar chega enquanto o anfitrião ainda conta o passo.
        while step_seen_by(&dono) != Some(step) {
            std::hint::spin_loop();
        }
        dono.node.set_party_started(started);
        dono.node.set_party_code(&format!("R{round}"));
        wait_until("o código chegar", || amigo.node.party().unwrap().code == format!("R{round}"));
        std::thread::sleep(std::time::Duration::from_millis(2));
        let seen = amigo.node.party().unwrap();
        assert_eq!((seen.started, seen.code), (started, format!("R{round}")), "rodada {round}");
    }
}

#[test]
fn party_encerrada_desliga_o_compartilhamento_que_ela_ligou() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let invite = chamar(&dono, &amigo);
    amigo.node.accept_party(&invite.party).unwrap();
    wait_until("entrar", || step_seen_by(&dono) == Some(Step::Preparing));

    dono.node.leave_party();
    assert!(dono.node.party().is_none());
    wait_until("o amigo saber do fim", || amigo.node.party().is_none());
    assert!(!dono.node.is_shared("REPO", "Turma"));
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("o modpack sumir", || amigo.packs(&dono).is_empty());
}

#[test]
fn party_nao_desliga_o_que_ja_estava_compartilhado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let invite = chamar(&dono, &amigo);
    assert!(!invite.temporary);
    dono.node.leave_party();
    assert!(dono.node.is_shared("REPO", "Turma"));
}

#[test]
fn party_recusada_e_abandonada_aparecem_como_saiu() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let invite = chamar(&dono, &amigo);
    amigo.node.decline_party(&invite.party);
    assert!(amigo.node.party_invites().is_empty());
    wait_until("o anfitrião ver a recusa", || step_seen_by(&dono) == Some(Step::Left));

    // Chamado de novo, pode entrar e depois sair.
    dono.node.invite_to_party(amigo.node.id()).unwrap();
    wait_until("o convite voltar", || !amigo.node.party_invites().is_empty());
    let invite = amigo.node.party_invites().remove(0);
    amigo.node.accept_party(&invite.party).unwrap();
    wait_until("entrar", || step_seen_by(&dono) == Some(Step::Preparing));
    amigo.node.leave_party();
    assert!(amigo.node.party().is_none());
    wait_until("o anfitrião ver a saída", || step_seen_by(&dono) == Some(Step::Left));
    assert_eq!(dono.node.party().unwrap().members.len(), 1);
}

#[test]
fn party_acaba_quando_o_anfitriao_fecha_o_app() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let invite = chamar(&dono, &amigo);
    amigo.node.accept_party(&invite.party).unwrap();
    let data = dono.data.clone();
    drop(dono);
    wait_until("a party acabar", || amigo.node.party().is_none());

    // E o compartilhamento que era só da party não volta com o app.
    let again = Pc::start(config(&data, "dono", &server.url()));
    assert!(!again.node.is_shared("REPO", "Turma"));
}

#[test]
fn party_so_chama_com_modpack_publicado_e_so_amigo() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    assert!(dono.node.invite_to_party(amigo.node.id()).is_err(), "sem party");
    dono.node.start_party("REPO", "Turma", 42).unwrap();
    assert!(dono.node.invite_to_party(amigo.node.id()).is_err(), "ainda não publicado");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    let estranho = Pc::new(tmp.path(), "estranho", &server);
    assert!(dono.node.invite_to_party(estranho.node.id()).is_err());
    assert!(dono.node.start_party("REPO", "Turma", 42).is_err(), "já está numa");
}

/* ---------- chat ---------- */

fn words(text: &str) -> Content {
    Content {
        text: text.into(),
        ..Content::default()
    }
}

fn say(from: &Pc, to: &Pc, text: &str) {
    from.node.send_message(to.node.id(), words(text)).unwrap();
}

fn texts(of: &Pc, friend: &str) -> Vec<String> {
    let messages = of.node.conversation(friend);
    messages.into_iter().map(|m| m.text).collect()
}

fn unread(of: &Pc, friend: &str) -> u32 {
    let friends = of.node.friends();
    friends.iter().find(|f| f.id == friend).unwrap().unread
}

#[test]
fn da_para_ver_o_que_vem_no_modpack_antes_de_seguir() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (dono, amigo) = (
        Pc::new(tmp.path(), "dono", &server),
        Pc::new(tmp.path(), "amigo", &server),
    );
    friends(&amigo, &dono);
    assert_eq!(amigo.node.friends()[0].slots, 0, "nada compartilhado");
    Profile::create(&dono.data, "REPO", "Turma").unwrap();
    local_mod(&dono);
    dono.publish("Turma");
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    assert_eq!(amigo.node.friends()[0].slots, 1);

    let slot = amigo.packs(&dono).remove(0).slot;
    let mods = amigo.node.pack_mods(dono.node.id(), &slot).unwrap();
    assert_eq!(mods.len(), 1);
    assert!(mods[0].local, "mod de fora da Thunderstore vem marcado");
    assert_eq!(amigo.packs(&dono).len(), 1);
    assert!(modlink_core::profile::list(&amigo.data, "REPO").is_empty(), "olhar não segue");
}

#[test]
fn o_nome_do_modpack_chega_inteiro_no_amigo() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (dono, amigo) = (
        Pc::new(tmp.path(), "dono", &server),
        Pc::new(tmp.path(), "amigo", &server),
    );
    friends(&amigo, &dono);
    // 48 letras: o maior nome de perfil que o app deixa criar.
    let name = "Noite do terror com nome comprido de verdade 123";
    assert_eq!(name.chars().count(), 48);
    Profile::create(&dono.data, "REPO", name).unwrap();
    dono.publish(name);
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    assert_eq!(amigo.packs(&dono)[0].profile, name);
}

#[test]
fn chat_chega_com_o_amigo_desligado_e_sai_do_servidor() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    let (ana_id, beto_id) = (ana.node.id().to_string(), beto.node.id().to_string());
    drop(beto);

    wait_until("o beto sair", || {
        ana.node.friends().iter().any(|f| f.id == beto_id && !f.online)
    });
    assert!(ana.node.chat_ready());
    ana.node.send_message(&beto_id, words("oi, beto")).unwrap();
    assert_eq!(server.count("mail:"), 1);
    assert_eq!(texts(&ana, &beto_id), ["oi, beto"]);
    assert!(ana.node.conversation(&beto_id)[0].mine);

    let beto = Pc::new(tmp.path(), "beto", &server);
    wait_until("a mensagem chegar", || texts(&beto, &ana_id) == ["oi, beto"]);
    wait_until("o servidor apagar", || server.count("mail:") == 0);
    assert_eq!(unread(&beto, &ana_id), 1);
    beto.node.mark_read(&ana_id).unwrap();
    assert_eq!(unread(&beto, &ana_id), 0);

    // Abrir de novo não traz a mensagem outra vez.
    drop(beto);
    let beto = Pc::new(tmp.path(), "beto", &server);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(texts(&beto, &ana_id), ["oi, beto"]);
    assert_eq!(unread(&beto, &ana_id), 0);
}

#[test]
fn a_lista_de_amigos_traz_a_ultima_mensagem_sem_marcar_como_vista() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    let ana_id = ana.node.id().to_string();
    let last = |of: &Pc, friend: &str| {
        let friends = of.node.friends();
        let message = friends.iter().find(|f| f.id == friend).unwrap().last.clone();
        message.map(|m| (m.text, m.mine))
    };
    assert_eq!(last(&beto, &ana_id), None);

    say(&ana, &beto, "um");
    say(&ana, &beto, "dois");
    wait_until("as duas chegarem", || unread(&beto, &ana_id) == 2);
    assert_eq!(last(&beto, &ana_id), Some(("dois".into(), false)));
    assert_eq!(last(&ana, beto.node.id()), Some(("dois".into(), true)));
    assert_eq!(unread(&beto, &ana_id), 2);
}

#[test]
fn chat_leva_gif_so_de_endereco_do_klipy() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    server.set_klipy("abc123");
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    wait_until("a chave chegar", || {
        ana.node.klipy_key().as_deref() == Some("abc123")
    });
    let gif = |url: &str| Content {
        gif: Some(Gif {
            url: url.into(),
            preview: String::new(),
            width: 164,
            height: 256,
        }),
        ..Content::default()
    };
    let url = "https://static.klipy.com/a/b.webp";
    ana.node.send_message(beto.node.id(), gif(url)).unwrap();
    assert!(ana.node.send_message(beto.node.id(), gif("https://mal.com/x.gif")).is_err());
    wait_until("o GIF chegar", || {
        let got = beto.node.conversation(ana.node.id());
        got.len() == 1 && got[0].gif.as_ref().is_some_and(|g| g.url == url)
    });
}

#[test]
fn chat_leva_sugestao_de_mod() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    let suggestion = Suggestion {
        game: "REPO".into(),
        full_name: "Zehs-REPOLib".into(),
    };
    let content = Content {
        suggestion: Some(suggestion.clone()),
        ..Content::default()
    };
    ana.node.send_message(beto.node.id(), content).unwrap();
    wait_until("a sugestão chegar", || {
        let got = beto.node.conversation(ana.node.id());
        got.len() == 1 && got[0].suggestion.as_ref() == Some(&suggestion)
    });
    let sent = ana.node.conversation(beto.node.id());
    assert_eq!(sent[0].suggestion, Some(suggestion.clone()));

    // A mesma sugestão duas vezes aparece uma só na busca, com quem mandou.
    let again = Content {
        suggestion: Some(suggestion),
        ..Content::default()
    };
    ana.node.send_message(beto.node.id(), again).unwrap();
    wait_until("a segunda chegar", || {
        beto.node.conversation(ana.node.id()).len() == 2
    });
    let listed = beto.node.suggestions("REPO");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].full_name, "Zehs-REPOLib");
    assert_eq!(listed[0].from, ["ana"]);
    assert!(ana.node.suggestions("REPO").is_empty(), "o que eu sugeri não volta");
    assert!(beto.node.suggestions("LethalCompany").is_empty(), "outro jogo");
}

#[test]
fn chat_responde_na_hora_e_mantem_a_ordem() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    say(&ana, &beto, "um");
    wait_until("chegar no beto", || texts(&beto, ana.node.id()) == ["um"]);
    std::thread::sleep(Duration::from_millis(30));
    say(&beto, &ana, "dois");
    wait_until("chegar na ana", || texts(&ana, beto.node.id()) == ["um", "dois"]);
    assert_eq!(texts(&beto, ana.node.id()), ["um", "dois"]);
}

#[test]
fn mensagem_adulterada_nao_entra_e_sai_do_servidor() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    let (ana_id, beto_id) = (ana.node.id().to_string(), beto.node.id().to_string());
    drop(beto);
    let key = format!("mail:{beto_id}:{ana_id}:{}", "0".repeat(32));
    server.put(&key, r#"{"at":0,"body":"lixo"}"#);

    let beto = Pc::new(tmp.path(), "beto", &server);
    wait_until("o servidor apagar", || server.count("mail:") == 0);
    assert!(beto.node.conversation(&ana_id).is_empty());
}

#[test]
fn desfazer_a_amizade_apaga_a_conversa_deste_pc() {
    let tmp = tempfile::tempdir().unwrap();
    let server = TestServer::start(0).unwrap();
    let (ana, beto) = (
        Pc::new(tmp.path(), "ana", &server),
        Pc::new(tmp.path(), "beto", &server),
    );
    friends(&ana, &beto);
    say(&ana, &beto, "oi");
    ana.node.unfriend(beto.node.id()).unwrap();
    assert!(ana.node.conversation(beto.node.id()).is_empty());
    assert!(ana.node.send_message(beto.node.id(), words("volta")).is_err());
}

/* ---------- compartilhar com o jogo aberto ---------- */

fn game_config(pc: &Pc, profile: &str) -> PathBuf {
    let path = pc.open(profile).dir.join("BepInEx/config/jogo.cfg");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

fn read_config(pc: &Pc, profile: &str) -> String {
    fs::read_to_string(game_config(pc, profile)).unwrap()
}

#[test]
fn com_o_jogo_aberto_vai_a_ultima_versao_estavel() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let config = game_config(&dono, "Turma");
    fs::write(&config, "vida = 100").unwrap();
    // O que o botão Jogar faz antes de abrir o jogo.
    pack::remember("REPO", &dono.open("Turma")).unwrap();
    // Com o jogo aberto, a configuração está pela metade.
    fs::write(&config, "vida = ").unwrap();
    dono.node.set_shared("REPO", "Turma", true).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| true), []);

    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();
    assert_eq!(read_config(&amigo, &name), "vida = 100");
    assert_eq!(amigo.dll(&name, "A-Um").unwrap(), "A-Um 1.0.0");

    // Jogo fechado: agora vai a nova.
    fs::write(&config, "vida = 500").unwrap();
    dono.publish("Turma");
    amigo.pull(&name);
    assert_eq!(read_config(&amigo, &name), "vida = 500");
}

#[test]
fn abrir_o_jogo_nao_troca_o_que_ja_foi_publicado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    let config = game_config(&dono, "Turma");
    fs::write(&config, "vida = 100").unwrap();
    dono.publish("Turma");
    wait_until("o modpack aparecer", || !amigo.packs(&dono).is_empty());
    let before = amigo.packs(&dono).remove(0).revision;

    fs::write(&config, "vida = ").unwrap();
    assert_eq!(dono.node.publish_changed(&|_| true), []);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(amigo.packs(&dono).remove(0).revision, before);
}

/// Dono com o "Turma" aberto a um amigo convidado, que já está igual.
fn community_pair(server: &TestServer, root: &Path) -> (Pc, Pc, String) {
    let (dono, amigo) = owner_and_friend(server, root);
    let invited = [amigo.node.id().to_string()];
    dono.node.set_members("REPO", "Turma", &invited).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap();
    (dono, amigo, name)
}

const CFG: &str = "BepInEx/config/jogo.cfg";

fn cfg(pc: &Pc, profile: &str) -> String {
    fs::read_to_string(pc.open(profile).dir.join(CFG)).unwrap_or_default()
}

fn write_cfg(pc: &Pc, profile: &str, text: &str) {
    let path = pc.open(profile).dir.join(CFG);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Como a tela faz para um convidado: grava aqui e avisa o dono.
fn member_set(member: &Pc, profile: &str, key: &str, value: &str) -> anyhow::Result<()> {
    let text = config::put(&cfg(member, profile), "Geral", key, value);
    let setting = Setting {
        path: CFG.into(),
        section: "Geral".into(),
        key: key.into(),
        value: value.into(),
    };
    member.node.change_settings("REPO", profile, vec![setting])?;
    write_cfg(member, profile, &text);
    Ok(())
}

/// O dono já tem um `.cfg`, e o convidado já o recebeu.
fn with_config(server: &TestServer, root: &Path) -> (Pc, Pc, String) {
    let (dono, amigo, name) = community_pair(server, root);
    write_cfg(&dono, "Turma", "[Geral]\nVida = 100\nDano = 5\n");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    amigo.pull(&name);
    (dono, amigo, name)
}

#[test]
fn comunitario_a_configuracao_do_convidado_vale_para_o_dono() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = with_config(&server, tmp.path());
    member_set(&amigo, &name, "Vida", "500").unwrap();
    dono.serve();
    assert_eq!(cfg(&dono, "Turma"), "[Geral]\nVida = 500\nDano = 5\n");
    amigo.confirmed(&name);
    assert_eq!(cfg(&amigo, &name), "[Geral]\nVida = 500\nDano = 5\n");
}

#[test]
fn comunitario_a_mudanca_pendente_nao_se_perde_quando_o_dono_publica() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = with_config(&server, tmp.path());
    member_set(&amigo, &name, "Vida", "500").unwrap();
    member_set(&amigo, &name, "Vida", "700").unwrap();
    assert_eq!(amigo.following(&name).pending.len(), 1, "só a última vale");
    // O dono mexe em outra coisa antes de atender.
    write_cfg(&dono, "Turma", "[Geral]\nVida = 100\nDano = 9\n");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    amigo.pull(&name);
    assert_eq!(cfg(&amigo, &name), "[Geral]\nVida = 700\nDano = 9\n");
}

#[test]
fn comunitario_o_dono_sem_o_arquivo_recebe_a_opcao() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    // O convidado já abriu o jogo com o mod; o dono ainda não.
    write_cfg(&amigo, &name, "[Geral]\nVida = 100\nDano = 5\n");
    member_set(&amigo, &name, "Vida", "500").unwrap();
    dono.serve();
    assert_eq!(cfg(&dono, "Turma"), "[Geral]\nVida = 500\n");
    amigo.confirmed(&name);
    assert_eq!(cfg(&amigo, &name), "[Geral]\nVida = 500\nDano = 5\n", "o arquivo completo fica");
}

#[test]
fn comunitario_sem_convite_nao_muda_configuracao() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap().unwrap();
    assert!(member_set(&amigo, &name, "Vida", "500").is_err());
}

#[test]
fn comunitario_pedido_grande_de_mods_cabe_na_caixa() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    let add = (0..60)
        .map(|n| modlink_core::pack::PackMod {
            full_name: format!("Autor-ModComNomeComprido{n}"),
            version: "1.0.0".into(),
            enabled: true,
            local: false,
            description: "d".repeat(250),
            icon: format!("https://gcdn.thunderstore.io/live/repository/icons/{n:0>60}.png"),
            dependencies: vec!["BepInEx-BepInExPack-5.4.2100".into(); 3],
            hash: String::new(),
        })
        .collect();
    amigo.node.change("REPO", &name, add, Vec::new()).unwrap();
    wait_until("o pedido grande chegar", || {
        dono.node.changes().iter().map(|c| c.change.add.len()).sum::<usize>() == 60
    });
}

impl Pc {
    fn following(&self, profile: &str) -> Follow {
        Follow::load(&self.open(profile)).unwrap()
    }

    /// Como a tela faz para um convidado: mexe no perfil e avisa o dono.
    fn member_install(&self, profile: &str, name: &str, version: &str) {
        let before = self.open(profile).mods;
        self.install(profile, name, version);
        let add = community::added(&before, &self.open(profile).mods);
        self.node.change("REPO", profile, add, Vec::new()).unwrap();
    }

    fn member_remove(&self, profile: &str, name: &str) {
        manager::uninstall(&mut self.open(profile), name).unwrap();
        self.node
            .change("REPO", profile, Vec::new(), vec![name.into()])
            .unwrap();
    }

    /// Como o app do dono faz com os pedidos que chegaram.
    fn serve(&self) {
        wait_until("o pedido chegar", || !self.node.changes().is_empty());
        for asked in self.node.changes() {
            let mut profile = self.open(&asked.profile);
            let files = self.node.change_files(&asked).expect("os arquivos do pedido");
            community::apply(&self.env(), &index(), &mut profile, &asked.change, &files).unwrap();
            self.node.finish_change(&asked.change.id).unwrap();
        }
        assert_eq!(self.node.publish_changed(&|_| false), []);
    }

    /// Como a tela faz com um `.zip`: instala aqui e avisa o dono.
    fn member_zip(&self, profile: &str, body: &str) -> anyhow::Result<()> {
        let zip = zip_of(&[
            ("manifest.json", r#"{"name":"Caseiro","version_number":"1.0.0"}"#),
            ("mod.dll", body),
        ]);
        manager::install_local(&self.env(), &mut self.open(profile), &zip)?;
        let installed = self.open(profile).find("Local-Caseiro").unwrap().clone();
        let add = vec![community::wanted(&installed)];
        self.node.change("REPO", profile, add, Vec::new())
    }

    /// O dono passa a aceitar `.zip`, ou deixa de aceitar, e o convidado fica sabendo.
    fn accept_files(&self, member: &Pc, profile: &str, accept: bool) {
        self.node.set_accept_files("REPO", "Turma", accept).unwrap();
        assert_eq!(self.node.publish_changed(&|_| false), []);
        wait_until("o convidado saber dos arquivos", || {
            member.sync(profile).unwrap();
            member.following(profile).files == accept
        });
    }

    /// Sincroniza até o dono confirmar tudo que foi pedido.
    fn confirmed(&self, profile: &str) {
        wait_until("o dono confirmar", || {
            self.sync(profile).unwrap();
            self.following(profile).pending.is_empty()
        });
    }
}

#[test]
fn comunitario_o_zip_do_convidado_chega_ao_dono() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    assert!(!amigo.following(&name).files);
    assert!(amigo.member_zip(&name, "feito em casa").is_err(), "o dono ainda não aceita");

    dono.accept_files(&amigo, &name, true);
    amigo.member_zip(&name, "feito em casa").unwrap();
    wait_until("o pedido chegar", || !dono.node.changes().is_empty());
    let asked = dono.node.changes().remove(0);
    dono.serve();
    assert_eq!(dono.dll("Turma", "Local-Caseiro").as_deref(), Some("feito em casa"));
    amigo.confirmed(&name);
    assert_eq!(amigo.dll(&name, "Local-Caseiro").as_deref(), Some("feito em casa"));
    assert!(dono.node.change_files(&asked).is_none(), "atendido: o arquivo não sai mais");
}

#[test]
fn comunitario_zip_trocado_por_um_mais_novo_nao_trava_o_pedido() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    dono.accept_files(&amigo, &name, true);

    amigo.member_zip(&name, "primeira").unwrap();
    amigo.member_zip(&name, "segunda").unwrap();
    assert_eq!(amigo.following(&name).pending.len(), 1);
    wait_until("o mais novo chegar", || {
        let asked = dono.node.changes();
        asked.len() == 1 && asked[0].change.id == amigo.following(&name).pending[0].id
    });
    dono.serve();
    assert_eq!(dono.dll("Turma", "Local-Caseiro").as_deref(), Some("segunda"));
}

#[test]
fn comunitario_zip_tirado_antes_do_dono_ver_nao_fica_esperando() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    dono.accept_files(&amigo, &name, true);

    amigo.member_zip(&name, "feito em casa").unwrap();
    amigo.member_remove(&name, "Local-Caseiro");
    wait_until("só a retirada ficar", || {
        let asked = dono.node.changes();
        asked.len() == 1 && asked[0].change.add.is_empty()
    });
    dono.serve();
    amigo.confirmed(&name);
    assert_eq!(dono.dll("Turma", "Local-Caseiro"), None);
}

#[test]
fn comunitario_sem_aceitar_zip_o_que_esperava_volta_atras() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    dono.accept_files(&amigo, &name, true);
    amigo.member_zip(&name, "feito em casa").unwrap();
    wait_until("o pedido chegar", || !dono.node.changes().is_empty());

    dono.accept_files(&amigo, &name, false);

    assert!(amigo.following(&name).pending.is_empty());
    assert_eq!(amigo.dll(&name, "Local-Caseiro"), None);
    assert!(dono.node.changes().is_empty());
}

#[test]
fn comunitario_arquivo_diferente_do_pedido_nao_instala() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    dono.accept_files(&amigo, &name, true);
    amigo.member_zip(&name, "feito em casa").unwrap();
    wait_until("o pedido chegar", || !dono.node.changes().is_empty());
    let asked = dono.node.changes().remove(0);
    let mut files = dono.node.change_files(&asked).unwrap();
    let other = zip_of(&[
        ("manifest.json", r#"{"name":"Caseiro","version_number":"1.0.0"}"#),
        ("mod.dll", "outra coisa"),
    ]);
    files.insert("Local-Caseiro".into(), other);

    let mut profile = dono.open("Turma");
    let applied = community::apply(&dono.env(), &index(), &mut profile, &asked.change, &files).unwrap();

    assert_eq!(applied.missing, ["Local-Caseiro"]);
    assert_eq!(dono.dll("Turma", "Local-Caseiro"), None);
}

#[test]
fn comunitario_o_convidado_poe_e_tira_mods() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    assert!(amigo.following(&name).community);

    amigo.member_install(&name, "B-Dois", "2.0.0");
    dono.serve();
    assert_eq!(dono.dll("Turma", "B-Dois").as_deref(), Some("B-Dois 2.0.0"));
    amigo.confirmed(&name);
    assert_eq!(amigo.dll(&name, "B-Dois").as_deref(), Some("B-Dois 2.0.0"));

    amigo.member_remove(&name, "A-Um");
    dono.serve();
    assert_eq!(dono.dll("Turma", "A-Um"), None);
    amigo.confirmed(&name);
    assert_eq!(amigo.dll(&name, "A-Um"), None);

    // Pedido de modpack não vira mensagem na conversa.
    assert!(dono.node.conversation(amigo.node.id()).is_empty());
}

#[test]
fn comunitario_o_pedido_sem_resposta_continua_no_perfil_de_quem_pediu() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());

    amigo.member_install(&name, "B-Dois", "1.0.0");
    dono.install("Turma", "C-Tres", "1.0.0");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    amigo.pull(&name);

    assert_eq!(amigo.dll(&name, "B-Dois").as_deref(), Some("B-Dois 1.0.0"));
    assert_eq!(amigo.dll(&name, "C-Tres").as_deref(), Some("C-Tres 1.0.0"));
    assert_eq!(amigo.following(&name).pending.len(), 1);
}

/// Como a tela faz para um convidado: liga ou desliga aqui e avisa o dono.
fn member_toggle(member: &Pc, profile: &str, name: &str, on: bool) -> anyhow::Result<()> {
    manager::set_enabled(&mut member.open(profile), name, on)?;
    let toggle = Toggle {
        full_name: name.into(),
        enabled: on,
    };
    member.node.change_enabled("REPO", profile, vec![toggle])
}

fn is_on(pc: &Pc, profile: &str, name: &str) -> Option<bool> {
    pc.open(profile).find(name).map(|m| m.enabled)
}

#[test]
fn comunitario_o_convidado_liga_e_desliga_mods() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());

    member_toggle(&amigo, &name, "A-Um", false).unwrap();
    dono.serve();
    assert_eq!(is_on(&dono, "Turma", "A-Um"), Some(false));
    assert_eq!(dono.dll("Turma", "A-Um"), None, "o jogo não carrega o desligado");
    amigo.confirmed(&name);
    assert_eq!(is_on(&amigo, &name, "A-Um"), Some(false));

    member_toggle(&amigo, &name, "A-Um", true).unwrap();
    dono.serve();
    assert_eq!(is_on(&dono, "Turma", "A-Um"), Some(true));
    amigo.confirmed(&name);
    assert_eq!(amigo.dll(&name, "A-Um").as_deref(), Some("A-Um 1.0.0"));
}

#[test]
fn comunitario_o_desligado_nao_volta_enquanto_o_dono_nao_responde() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    member_toggle(&amigo, &name, "A-Um", false).unwrap();
    member_toggle(&amigo, &name, "A-Um", true).unwrap();
    member_toggle(&amigo, &name, "A-Um", false).unwrap();
    assert_eq!(amigo.following(&name).pending.len(), 1, "só a última escolha vale");

    // O dono mexe em outra coisa antes de atender.
    dono.install("Turma", "C-Tres", "1.0.0");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    amigo.pull(&name);
    assert_eq!(is_on(&amigo, &name, "A-Um"), Some(false));
}

#[test]
fn comunitario_trocar_a_versao_nao_religa_o_mod_desligado() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    amigo.member_install(&name, "B-Dois", "1.0.0");
    member_toggle(&amigo, &name, "B-Dois", false).unwrap();
    amigo.member_install(&name, "B-Dois", "2.0.0");

    dono.install("Turma", "C-Tres", "1.0.0");
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    amigo.pull(&name);
    assert_eq!(is_on(&amigo, &name, "B-Dois"), Some(false));

    wait_until("os três pedidos chegarem", || dono.node.changes().len() == 3);
    dono.serve();
    assert_eq!(is_on(&dono, "Turma", "B-Dois"), Some(false));
    assert_eq!(dono.open("Turma").find("B-Dois").unwrap().version, "2.0.0");
}

#[test]
fn comunitario_so_quem_foi_convidado_mexe() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap();

    assert!(!amigo.following(&name).community);
    let refused = amigo
        .node
        .change("REPO", &name, Vec::new(), vec!["A-Um".into()]);
    assert!(refused.is_err());
    assert!(member_toggle(&amigo, &name, "A-Um", false).is_err());
}

#[test]
fn comunitario_quem_sai_volta_ao_modpack_do_dono() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo, name) = community_pair(&server, tmp.path());
    amigo.member_install(&name, "B-Dois", "1.0.0");

    dono.node.set_members("REPO", "Turma", &[]).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| false), []);
    wait_until("o convite sair", || {
        amigo.sync(&name).unwrap();
        !amigo.following(&name).community
    });

    assert_eq!(amigo.dll(&name, "B-Dois"), None);
    assert!(amigo.following(&name).pending.is_empty());
    // O pedido já tinha chegado, mas quem saiu não mexe mais.
    assert!(dono.node.changes().is_empty());
    assert!(dono.node.is_shared("REPO", "Turma"));
}

#[test]
fn comunitario_o_convite_chega_sem_o_modpack_mudar() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (dono, amigo) = owner_and_friend(&server, tmp.path());
    dono.publish("Turma");
    let name = amigo.follow(&dono, false);
    amigo.sync(&name).unwrap();

    let invited = [amigo.node.id().to_string()];
    dono.node.set_members("REPO", "Turma", &invited).unwrap();
    assert_eq!(dono.node.publish_changed(&|_| false), []);

    // O app só baixa o modpack quando ele muda; o convite não pode depender disso.
    let told = std::cell::Cell::new(None);
    wait_until("o convite chegar", || {
        told.set(amigo.node.refresh_follow("REPO", &name).unwrap());
        told.get().is_some()
    });
    assert_eq!(told.get(), Some(true));
    assert!(amigo.following(&name).community);
}

#[test]
fn comunitario_muita_coisa_de_uma_vez_vai_em_partes() {
    let server = TestServer::start(0).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (_dono, amigo, name) = community_pair(&server, tmp.path());
    let remove: Vec<String> = (0..61).map(|n| format!("A-Mod{n}")).collect();

    amigo.node.change("REPO", &name, Vec::new(), remove).unwrap();

    assert_eq!(amigo.following(&name).pending.len(), 2);
}
