fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=FALDESK_SERVER");
    println!("cargo::rustc-check-cfg=cfg(soft)");
    // Sama dengan `crates/media/build.rs`.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|o| o == "linux") || std::env::var_os("CARGO_FEATURE_WIN7").is_some() { println!("cargo::rustc-cfg=soft"); }
    // Di macOS ikon dan nama berasal dari paket .app; lihat packaging/macos.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() { return; }
    winresource::WindowsResource::new().set_icon("assets/icon.ico").set("FileDescription", "FalDesk").set("ProductName", "FalDesk").set("CompanyName", "FalDesk").set("LegalCopyright", "© 2026 Faleh. Lisensi MIT.").set("OriginalFilename", if cfg!(feature = "win7") { "FalDesk-Win7.exe" } else { "FalDesk.exe" }).set("Comments", "Lightweight. Fast. Reliable.").compile().expect("menanam ikon");
}
