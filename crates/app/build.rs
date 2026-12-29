fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=FALDESK_SERVER");
    // Di macOS ikon dan nama berasal dari paket .app; lihat packaging/macos.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() { return; }
    winresource::WindowsResource::new().set_icon("assets/icon.ico").set("FileDescription", "FalDesk").set("ProductName", "FalDesk").set("Comments", "Lightweight. Fast. Reliable.").compile().expect("menanam ikon");
}
