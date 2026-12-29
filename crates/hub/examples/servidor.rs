//! Servidor de teste para rodar duas cópias do app no mesmo PC.
//! `cargo run -p modlink-hub --features native --example servidor [porta]`

use modlink_hub::native::TestServer;

fn main() -> std::io::Result<()> {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8787);
    let server = TestServer::start(port)?;
    println!("servidor de teste em {}", server.url());
    loop {
        std::thread::park();
    }
}
