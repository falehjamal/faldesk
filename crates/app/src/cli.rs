//! Baris perintah, untuk Windows dan Linux.
#[cfg(not(target_os = "macos"))]
#[path = "cli_desktop.rs"]
mod imp;

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> { imp::main() }

#[cfg(target_os = "macos")]
fn main() {
    eprintln!("faldesk-cli hanya untuk Windows dan Linux. Di Mac, buka FalDesk.");
    std::process::exit(1);
}
