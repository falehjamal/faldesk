//! Baris perintah. Host dan pengujiannya butuh Windows, jadi begitu juga ini.
#[cfg(windows)]
#[path = "cli_windows.rs"]
mod imp;

#[cfg(windows)]
fn main() -> anyhow::Result<()> { imp::main() }

#[cfg(not(windows))]
fn main() {
    eprintln!("faldesk-cli hanya untuk Windows. Di Mac, buka FalDesk.");
    std::process::exit(1);
}
