fn main() {
    // O instalador NSIS que vai dentro da janela. Sem ele (compilação comum e
    // testes) vai vazio, e o programa se recusa a instalar.
    println!("cargo:rerun-if-env-changed=ASTERLINK_MOTOR");
    let engine = match std::env::var_os("ASTERLINK_MOTOR") {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", path.to_string_lossy());
            std::fs::read(&path).expect("não abri o arquivo de ASTERLINK_MOTOR")
        }
        None => Vec::new(),
    };
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("sem OUT_DIR"));
    std::fs::write(out.join("motor.bin"), engine).expect("não gravei o motor");
    tauri_build::build()
}
